//! Resolved declaration identity and module-disambiguation tests.

use super::*;

#[test]
fn blanket_operators_keep_arity_and_the_resolved_element_requirement() {
    let text = r#"module arrays;
        struct Word(integer);
        impl<T: UnaryOperator<"flip", T>> UnaryOperator<"flip", T> for [T] {
            fn apply() -> [T] { return self; }
        }
        impl<T: BinaryOperator<"flip", T, T>> BinaryOperator<"flip", T, T> for [T] {
            fn apply(rhs: [T]) -> [T] { return rhs; }
        }
        impl UnaryOperator<"flip", Word> for Word {
            fn apply() -> Word { return self; }
        }
        impl BinaryOperator<"flip", Word, Word> for Word {
            fn apply(rhs: Word) -> Word { return rhs; }
        }
        trait Other { fn apply(rhs: Word) -> Word; }
        impl Other for Word { fn apply(rhs: Word) -> Word { return rhs; } }"#;
    for reverse in [false, true] {
        let mut sink = DiagnosticSink::new();
        let mut modules = [crate::syntax::parse_module(FileId(0), text, &mut sink)];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let mut index = crate::ir::functions::FunctionIndex::new(&resolved);
        let implementations: Vec<_> = modules[0]
            .items
            .iter()
            .filter_map(|item| match item {
                ast::Item::Impl(implementation) => Some(implementation),
                _ => None,
            })
            .collect();
        for i in 0..implementations.len() {
            let i = if reverse {
                implementations.len() - 1 - i
            } else {
                i
            };
            index.insert_operator_impl(implementations[i]);
        }
        assert!(index.has_blanket_array_operator("flip", 0));
        assert!(index.has_blanket_array_operator("flip", 1));
        assert!(index.blanket_operator_accepts("flip", 0, implementations[2]));
        assert!(index.blanket_operator_accepts("flip", 1, implementations[3]));
        assert!(!index.blanket_operator_accepts("flip", 1, implementations[2]));
        assert!(!index.blanket_operator_accepts("flip", 1, implementations[4]));
    }
}

#[test]
fn renamed_trait_hook_keeps_its_operator_without_granting_it_to_a_namesake() {
    let sources = [
        "module core::renamed;
         pub trait Plus<Rhs, Out> { fn add(rhs: Rhs) -> Out; }
         attr lang for Plus = \"add\";",
        "module user;
         use core::renamed::Plus;
         struct Word { pub value: integer }
         impl Plus<Word, integer> for Word {
             fn add(rhs: Word) -> integer { return self.value + rhs.value; }
         }
         trait Add<Rhs, Out> { fn add(rhs: Rhs) -> Out; }
         struct Plain { pub value: integer }
         impl Add<Plain, integer> for Plain {
             fn add(rhs: Plain) -> integer { return self.value - rhs.value; }
         }
         fn sum(x: Word, y: Word) -> integer { return x + y; }",
    ];
    for reverse in [false, true] {
        let mut sink = DiagnosticSink::new();
        let mut modules = sources
            .iter()
            .enumerate()
            .map(|(i, source)| crate::syntax::parse_module(FileId(i as u32), source, &mut sink))
            .collect::<Vec<_>>();
        if reverse {
            modules.reverse();
        }
        crate::syntax::imports::desugar(&mut modules, &mut sink);
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let typed = crate::types::check(&modules, &resolved, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let user = modules
            .iter()
            .find(|module| module.span.file == FileId(1))
            .unwrap();
        let mut index = crate::ir::FunctionIndex::new(&resolved);
        for item in modules.iter().flat_map(|module| &module.items) {
            index.insert_declaration(item);
        }
        for implementation in user.items.iter().filter_map(|item| match item {
            ast::Item::Impl(implementation) => Some(implementation),
            _ => None,
        }) {
            index.insert_operator_impl(implementation);
            let owner = index.impl_owner(&implementation.target).unwrap();
            let role = index
                .trait_path_key(implementation.trait_.as_ref().unwrap())
                .unwrap();
            let executable = index
                .select_binary_operator("+", owner, Some(&index.type_input(owner.0)))
                .map(|selected| selected.function);
            if role == "Add" {
                let expected = implementation
                    .items
                    .iter()
                    .find_map(|item| match item {
                        ast::ImplItem::Fn(function) => Some(function),
                        _ => None,
                    })
                    .unwrap();
                assert!(std::ptr::eq(executable.unwrap(), expected));
            } else {
                assert_eq!(role, "user::Add");
                assert!(executable.is_none());
            }
        }
        let ast::Item::Fn(sum) = user.items.last().unwrap() else {
            panic!("sum fixture")
        };
        let ast::Stmt::Return {
            value: Some(value), ..
        } = &sum.body.as_ref().unwrap().stmts[0]
        else {
            panic!("return fixture")
        };
        assert_eq!(
            typed.expr_type(ast::expr_span(value)),
            Some(&crate::types::Ty::Integer)
        );
    }
}

/// These historical fixtures inspect small normalized expression bodies;
/// production compiler products and dedicated projection tests retain IDs.
fn lower(
    modules: &[Module],
    resolved: &Resolved,
    hierarchy: &Hierarchy,
    sink: &mut DiagnosticSink,
) -> Design {
    let mut design = crate::ir::lower(modules, resolved, hierarchy, sink);
    expand_fixture_expressions(&mut design);
    design
}

#[test]
/// Entities with the same leaf name in different modules lower their own
/// resolved bodies rather than one shadowing the other.
fn equal_entity_leaves_lower_the_resolved_bodies() {
    let sources = [
        (
            "module a; pub entity Cell { a: Bit in, y: Bit out } \
                 impl Cell { y = a; }",
            FileId(0),
        ),
        (
            "module b; pub entity Cell { b: Bit in, z: Bit out } \
                 impl Cell { z = b; }",
            FileId(1),
        ),
        (
            "module user; entity Top { a: Bit in, b: Bit in, y: Bit out, z: Bit out } \
                 impl Top { \
                   let left: a::Cell = { .a = a, .y = y }; \
                   let right: b::Cell = { .b = b, .z = z }; \
                 }",
            FileId(2),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    let names: HashSet<&str> = design
        .signals
        .iter()
        .map(|signal| signal.path.as_str())
        .collect();

    assert!(names.contains("Top.left.a"));
    assert!(names.contains("Top.left.y"));
    assert!(names.contains("Top.right.b"));
    assert!(names.contains("Top.right.z"));
    assert!(!names.contains("Top.left.z"));
    assert!(!names.contains("Top.right.y"));
}

#[test]
fn impl_self_constructor_keys_follow_lexical_alias_owners() {
    let mut sources = [
        "module left; pub struct Rate(real); type Alias = Rate;
         impl Suffix<\"leftunit\", real> for Alias {
             static fn suffix(value: real) -> Self { return Self(value); }
         }
         fn ordinary(value: real) -> real { return value; }",
        "module right; pub struct Rate(real); type Alias = Rate;
         impl Suffix<\"rightunit\", real> for Alias {
             static fn suffix(value: real) -> Self { return Self(value); }
         }
         fn ordinary(value: real) -> real { return value; }",
    ];
    for _ in 0..2 {
        let mut sink = DiagnosticSink::new();
        let mut modules: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let mut functions = FunctionIndex::new(&resolved);
        for item in modules.iter().flat_map(|module| &module.items) {
            functions.insert_declaration(item);
        }
        let mut owners = Vec::new();
        for module in &modules {
            let structure = module
                .items
                .iter()
                .find_map(|item| match item {
                    ast::Item::Struct(declaration) => Some(declaration),
                    _ => None,
                })
                .unwrap();
            let expected = functions.struct_decl_key(&structure.name);
            owners.push(expected.clone());
            let suffix = module
                .items
                .iter()
                .find_map(|item| match item {
                    ast::Item::Impl(implementation) => {
                        implementation.items.iter().find_map(|item| match item {
                            ast::ImplItem::Fn(function) => Some(function),
                            _ => None,
                        })
                    }
                    _ => None,
                })
                .unwrap();
            let ast::Type::Path(result) = suffix.ret.as_ref().unwrap() else {
                panic!("Self result");
            };
            let ast::Stmt::Return {
                value: Some(ast::Expr::Call { callee, .. }),
                ..
            } = &suffix.body.as_ref().unwrap().stmts[0]
            else {
                panic!("constructor return");
            };
            let ast::Expr::Path(constructor) = callee.as_ref() else {
                panic!("Self constructor");
            };
            assert_eq!(functions.struct_path_key(result), Some(expected.clone()));
            assert_eq!(
                functions.struct_path_key(constructor),
                Some(expected.clone())
            );
            assert_eq!(functions.type_owner_key(constructor), Some(expected));
            let ordinary = module
                .items
                .iter()
                .find_map(|item| match item {
                    ast::Item::Fn(function) => Some(function),
                    _ => None,
                })
                .unwrap();
            let ast::Stmt::Return {
                value: Some(ast::Expr::Path(value)),
                ..
            } = &ordinary.body.as_ref().unwrap().stmts[0]
            else {
                panic!("ordinary parameter");
            };
            assert!(functions.struct_path_key(value).is_none());
            assert!(functions.type_owner_key(value).is_none());
        }
        assert_ne!(owners[0], owners[1]);
        sources.reverse();
    }
}

#[test]
/// Equal root entity leaves get distinct qualified signal paths.
fn equal_root_entity_leaves_get_distinct_qualified_paths() {
    let sources = [
        (
            "module a; pub entity Root { value: integer out } \
                 impl Root { value = 11; }",
            FileId(0),
        ),
        (
            "module b; pub entity Root { value: integer out } \
                 impl Root { value = 22; }",
            FileId(1),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );

    let driven = |path: &str| {
        let signal = design
            .signals
            .iter()
            .position(|signal| signal.path == path)
            .expect("missing root output") as u32;
        design
            .drivers
            .iter()
            .find(|driver| driver.target == SignalId(signal))
            .map(|driver| driver.expr.clone())
    };
    assert!(matches!(driven("a::Root.value"), Some(Expr::Const(11))));
    assert!(matches!(driven("b::Root.value"), Some(Expr::Const(22))));
    assert_eq!(hierarchy.to_tree_string(), "a::Root\nb::Root\n");
}

#[test]
/// Free functions with the same leaf name likewise lower their own bodies.
fn equal_free_function_leaves_lower_the_resolved_bodies() {
    let sources = [
        (
            "module a::math; pub fn select() -> integer { return 11; }",
            FileId(0),
        ),
        (
            "module b::math; pub fn select() -> integer { return 22; }",
            FileId(1),
        ),
        (
            "module user; entity Top { left: integer out, right: integer out } \
                 impl Top { left = a::math::select(); right = b::math::select(); }",
            FileId(2),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );

    let driven = |path: &str| {
        let signal = design
            .signals
            .iter()
            .position(|signal| signal.path == path)
            .expect("missing output signal") as u32;
        design
            .drivers
            .iter()
            .find(|driver| driver.target == SignalId(signal))
            .map(|driver| driver.expr.clone())
    };
    assert!(matches!(driven("Top.left"), Some(Expr::Const(11))));
    assert!(matches!(driven("Top.right"), Some(Expr::Const(22))));
}

#[test]
/// An entity associated function keeps its resolved owner, so two entities
/// with the same leaf name do not share one.
fn entity_associated_functions_keep_resolved_owner_identity() {
    let sources = [
        (
            "module a; pub entity Device {} \
                 impl Device { pub static fn tag() -> integer { return 11; } }",
            FileId(0),
        ),
        (
            "module b; pub entity Device {} \
                 impl Device { pub static fn tag() -> integer { return 22; } }",
            FileId(1),
        ),
        (
            "module user; entity Top { left: integer out, right: integer out } \
                 impl Top { left = a::Device::tag(); right = b::Device::tag(); }",
            FileId(2),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let index = FunctionIndex::new(&resolved);
    let owner_keys: Vec<String> = modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| match item {
            ast::Item::Impl(im) => index.type_head_key(&im.target),
            _ => None,
        })
        .collect();
    assert_eq!(owner_keys, ["a::Device", "b::Device", "user::Top"]);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );

    let driven = |path: &str| {
        let signal = design
            .signals
            .iter()
            .position(|signal| signal.path == path)
            .expect("missing output signal") as u32;
        design
            .drivers
            .iter()
            .find(|driver| driver.target == SignalId(signal))
            .map(|driver| driver.expr.clone())
    };
    let left = driven("Top.left");
    let right = driven("Top.right");
    assert!(
        matches!(left, Some(Expr::Const(11))),
        "wrong left driver: {left:?}"
    );
    assert!(
        matches!(right, Some(Expr::Const(22))),
        "wrong right driver: {right:?}"
    );
}

#[test]
/// Type aliases with the same leaf name keep their own representations.
fn equal_type_alias_leaves_keep_the_resolved_representation() {
    let sources = [
        (
            "module a; pub type Scalar = integer<-16..15>; pub type Value = Scalar;",
            FileId(0),
        ),
        (
            "module b; pub type Scalar = integer<-128..127>; pub type Value = Scalar;",
            FileId(1),
        ),
        (
            "module user; entity Top { left: a::Value in, right: b::Value in }",
            FileId(2),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );

    let signal = |suffix: &str| {
        design
            .signals
            .iter()
            .find(|signal| signal.path.ends_with(suffix))
            .expect("missing aliased signal")
    };
    assert_eq!(signal(".left").width, 5);
    assert_eq!(signal(".left").range, Some((-16, 15)));
    assert_eq!(signal(".right").width, 8);
    assert_eq!(signal(".right").range, Some((-128, 127)));
    assert!(signal(".left").integer && signal(".right").integer);
}

#[test]
/// Enums with the same leaf name keep distinct variants, widths and symbols.
fn equal_enum_leaves_keep_variants_widths_and_symbols_distinct() {
    let sources = [
        (
            "module a; pub enum Base { Idle = 3, Run = 7 } pub enum State(Base);",
            FileId(0),
        ),
        (
            "module b; pub enum Base { Low = 1, Mid = 4, High = 9 } pub enum State(Base);",
            FileId(1),
        ),
        (
            "module user; entity Top { left: a::State out, right: b::State out } \
                 impl Top { left = a::State::Run; right = b::State::High; }",
            FileId(2),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );

    let signal = |suffix: &str| {
        design
            .signals
            .iter()
            .find(|signal| signal.path.ends_with(suffix))
            .expect("missing enum signal")
    };
    assert_eq!(signal(".left").width, 1);
    assert_eq!(signal(".left").enum_type.as_deref(), Some("a::State"));
    assert_eq!(signal(".right").width, 2);
    assert_eq!(signal(".right").enum_type.as_deref(), Some("b::State"));
    let run = code_of(&design, "a::State", "Run");
    let high = code_of(&design, "b::State", "High");
    assert_eq!(design.enum_number("a::State", run), 7);
    assert_eq!(design.enum_number("b::State", high), 9);
    let driven = |suffix: &str| {
        let target = design
            .signals
            .iter()
            .position(|signal| signal.path.ends_with(suffix))
            .expect("missing driven enum signal") as u32;
        design
            .drivers
            .iter()
            .find(|driver| driver.target == SignalId(target))
            .map(|driver| driver.expr.clone())
    };
    assert!(matches!(driven(".left"), Some(Expr::Const(code)) if code == run));
    assert!(matches!(driven(".right"), Some(Expr::Const(code)) if code == high));
}

#[test]
/// Structs with the same leaf name keep distinct fields, layouts and
/// drivers.
fn equal_struct_leaves_keep_fields_layouts_and_drivers_distinct() {
    let sources = [
        (
            "module a; pub struct Pair { pub left: integer<0..7> }",
            FileId(0),
        ),
        (
            "module b; pub struct Pair { pub right: integer<0..31> }",
            FileId(1),
        ),
        (
            "module user; entity Top { a_pair: a::Pair out, b_pair: b::Pair out } \
                 impl Top { a_pair = { .left = 5 }; b_pair = { .right = 17 }; }",
            FileId(2),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );

    let left = design
        .signals
        .iter()
        .find(|signal| signal.path.ends_with(".a_pair.left"))
        .expect("module a field");
    let right = design
        .signals
        .iter()
        .find(|signal| signal.path.ends_with(".b_pair.right"))
        .expect("module b field");
    assert_eq!(left.width, 3);
    assert_eq!(right.width, 5);
    assert!(design
        .signals
        .iter()
        .all(|signal| !signal.path.ends_with(".a_pair.right")));
    assert!(design
        .signals
        .iter()
        .all(|signal| !signal.path.ends_with(".b_pair.left")));
    assert!(matches!(
        &design.source_layouts["Top.a_pair"].kind,
        LayoutKind::Struct { name, .. } if name == "a::Pair"
    ));
    assert!(matches!(
        &design.source_layouts["Top.b_pair"].kind,
        LayoutKind::Struct { name, .. } if name == "b::Pair"
    ));
    let driver_value = |signal: &Signal| {
        let id = design
            .signals
            .iter()
            .position(|candidate| std::ptr::eq(candidate, signal))
            .expect("signal index") as u32;
        design
            .drivers
            .iter()
            .find(|driver| driver.target == SignalId(id))
            .map(|driver| driver.expr.clone())
    };
    assert!(matches!(driver_value(left), Some(Expr::Const(5))));
    assert!(matches!(driver_value(right), Some(Expr::Const(17))));
}

#[test]
/// View method dispatch uses both the view and the backing type's identity.
fn applied_view_methods_dispatch_on_view_and_backing_identity() {
    let source = "module m; \
            struct Stream { value: integer } struct Queue { value: integer } \
            view Port for Stream { value out } view Port for Queue { value out } \
            impl Stream Port { pub fn drive() { self.value = 11; } } \
            impl Queue Port { pub fn drive() { self.value = 22; } } \
            entity Top { stream: Stream Port, queue: Queue Port } \
            impl Top { stream.drive(); queue.drive(); }";
    let mut sink = DiagnosticSink::new();
    let module = crate::syntax::parse_module(FileId(0), source, &mut sink);
    let mut modules = [module];
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );

    let driven = |suffix: &str| {
        let target = design
            .signals
            .iter()
            .position(|signal| signal.path.ends_with(suffix))
            .expect("missing applied-view field") as u32;
        design
            .drivers
            .iter()
            .find(|driver| driver.target == SignalId(target))
            .map(|driver| driver.expr.clone())
    };
    assert!(matches!(driven(".stream.value"), Some(Expr::Const(11))));
    assert!(matches!(driven(".queue.value"), Some(Expr::Const(22))));

    let private = source.replacen("pub fn drive", "fn drive", 1);
    let mut sink = DiagnosticSink::new();
    let mut modules = [crate::syntax::parse_module(FileId(0), &private, &mut sink)];
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    crate::types::check(&modules, &resolved, &mut sink);
    assert_eq!(sink.error_count(), 1, "{:#?}", sink.diagnostics());
    assert!(sink.diagnostics().iter().any(|diagnostic| {
        diagnostic.code == Some(crate::diag::codes::PRIVATE_MEMBER)
            && diagnostic.message.contains("m::Stream::drive")
    }));
}

#[test]
/// Views and traits with the same leaf name keep module-specific semantics.
fn equal_view_and_trait_leaves_keep_module_specific_semantics() {
    let sources = [
        (
            "module common; pub struct Bus { pub data: integer, pub ready: integer }",
            FileId(0),
        ),
        (
            "module a; \
                 pub trait Measure { static fn tag() -> integer { return 11; } } \
                 pub struct Device(integer); impl Measure for Device {} \
                 pub view Endpoint for common::Bus { data out, ready in }",
            FileId(1),
        ),
        (
            "module b; \
                 pub trait Measure { static fn tag() -> integer { return 22; } } \
                 pub struct Device(integer); impl Measure for Device {} \
                 pub view Endpoint for common::Bus { data in, ready out }",
            FileId(2),
        ),
        (
            "module user; entity Top { \
                   left_tag: integer out, right_tag: integer out, \
                   left: common::Bus a::Endpoint, right: common::Bus b::Endpoint, \
                   left_seen: integer out, right_seen: integer out \
                 } \
                 impl Top { \
                   left_tag = a::Device::tag(); right_tag = b::Device::tag(); \
                   left.data = 1; left_seen = left.ready; \
                   right.ready = 1; right_seen = right.data; \
                 }",
            FileId(3),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );

    let driven = |suffix: &str| {
        let target = design
            .signals
            .iter()
            .position(|signal| signal.path.ends_with(suffix))
            .expect("missing driven signal") as u32;
        design
            .drivers
            .iter()
            .find(|driver| driver.target == SignalId(target))
            .map(|driver| driver.expr.clone())
    };
    assert!(matches!(driven(".left_tag"), Some(Expr::Const(11))));
    assert!(matches!(driven(".right_tag"), Some(Expr::Const(22))));

    let view = |path: &str| match &design.source_layouts[path].kind {
        LayoutKind::Struct {
            view: Some(view),
            fields,
            ..
        } => (
            view.as_str(),
            fields
                .iter()
                .map(|field| field.direction.clone())
                .collect::<Vec<_>>(),
        ),
        other => panic!("{path} is not an applied view: {other:#?}"),
    };
    assert_eq!(
        view("Top.left"),
        (
            "a::Endpoint@Bus",
            vec![Some(LayoutDirection::Out), Some(LayoutDirection::In)]
        )
    );
    assert_eq!(
        view("Top.right"),
        (
            "b::Endpoint@Bus",
            vec![Some(LayoutDirection::In), Some(LayoutDirection::Out)]
        )
    );
}

#[test]
fn borrowed_view_layouts_keep_normalized_roles_and_source_directions() {
    let mut sources = [
        "module common;
         pub struct Bus { pub data: integer, pub ready: integer }
         pub type Alias = Bus;",
        "module roles;
         pub view Source for common::Alias { data out, ready in }
         pub type Port = common::Alias Source;",
        "module user;
         entity Top {
             direct: common::Bus roles::Source,
             backing_alias: common::Alias roles::Source,
             role_alias: roles::Port,
             lanes: [common::Alias; 2] roles::Source
         }
         impl Top {}",
    ];
    for _ in 0..2 {
        let mut sink = DiagnosticSink::new();
        let mut modules: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let typed = crate::types::check(&modules, &resolved, &mut sink);
        let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
        let design = lower(&modules, &resolved, &hierarchy, &mut sink);
        assert_eq!(sink.error_count(), 0, "{:?}", sink.diagnostics());
        for field in [
            "direct",
            "backing_alias",
            "role_alias",
            "lanes[0]",
            "lanes[1]",
        ] {
            let LayoutKind::Struct { view, fields, .. } =
                &design.source_layouts[&format!("Top.{field}")].kind
            else {
                panic!("{field} must retain its structural interface");
            };
            assert_eq!(view.as_deref(), Some("Source@Bus"));
            assert_eq!(
                fields
                    .iter()
                    .map(|field| (&*field.name, field.direction.clone()))
                    .collect::<Vec<_>>(),
                vec![
                    ("data", Some(LayoutDirection::Out)),
                    ("ready", Some(LayoutDirection::In))
                ]
            );
        }
        sources.reverse();
    }
}

#[test]
/// A user trait named like a compiler hook keeps its own module identity and
/// does not become the hook.
fn custom_traits_named_like_hooks_keep_their_module_identity() {
    let sources = [
        (
            "module std::ops; pub trait From<Source> { static fn from(value: Source) -> Self; }",
            FileId(0),
        ),
        (
            "module a; pub trait From { static fn tag() -> integer { return 11; } } \
                 pub struct Item(integer); impl From for Item {}",
            FileId(1),
        ),
        (
            "module b; pub trait From { static fn tag() -> integer { return 22; } } \
                 pub struct Item(integer); impl From for Item {}",
            FileId(2),
        ),
        (
            "module user; entity Top { left: integer out, right: integer out } \
                 impl Top { left = a::Item::tag(); right = b::Item::tag(); }",
            FileId(3),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );

    let driven = |suffix: &str| {
        let target = design
            .signals
            .iter()
            .position(|signal| signal.path.ends_with(suffix))
            .expect("missing trait-default output") as u32;
        design
            .drivers
            .iter()
            .find(|driver| driver.target == SignalId(target))
            .map(|driver| driver.expr.clone())
    };
    assert!(matches!(driven(".left"), Some(Expr::Const(11))));
    assert!(matches!(driven(".right"), Some(Expr::Const(22))));
}

#[test]
/// A user trait named like the logic encoding cannot manufacture backend
/// metadata; the encoding comes from std's declaration.
fn custom_logic_encoding_trait_cannot_create_backend_metadata() {
    let sources = [
        ("module std::logic; pub trait LogicEncoding {}", FileId(0)),
        (
            "module custom; pub trait LogicEncoding { \
                    fn to_bool() -> integer; \
                    fn is_binary() -> integer; \
                    fn is_high_impedance() -> integer; \
                    fn to_x01() -> Self; \
                 } \
                 pub enum State { A, B } \
                 impl LogicEncoding for State { \
                    fn to_bool() -> integer { return 0; } \
                    fn is_binary() -> integer { return 1; } \
                    fn is_high_impedance() -> integer { return 0; } \
                    fn to_x01() -> State { return self; } \
                 }",
            FileId(1),
        ),
        (
            "module user; entity Top { y: integer out } impl Top { y = 1; }",
            FileId(2),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );
    assert!(
        !design.logic_encodings.contains_key("custom::State"),
        "a same-leaf user trait must not become the canonical std hook"
    );
}

#[test]
/// Array-family recognition is structural: it follows the nominal shape, not
/// a trait name.
fn nominal_array_shape_selects_array_family_not_a_trait_name() {
    let sources = [
        ("module scalar; pub struct Word(integer);", FileId(0)),
        (
            "module arrays; #[vector] pub struct Word([integer]);",
            FileId(1),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let fns = FunctionIndex::new(&resolved);
    let families: std::collections::HashSet<String> = array_families(&modules, &fns)
        .into_iter()
        .filter_map(|family| fns.nominal_type_key(family))
        .collect();
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );
    assert!(!families.contains("scalar::Word"));
    assert!(families.contains("arrays::Word"));
}

#[test]
fn nominal_array_families_share_alias_and_applied_declaration_contracts() {
    let mut sources = [
        "module left;
         pub enum Digit { '0' = 5, '1' = 17 }
         pub type Storage = [Digit; 9..7];
         #[vector] pub struct Words(Storage);
         pub struct Chained(Words);
         #[vector] pub struct Array<N: integer>([Digit; N]);
         pub struct Applied(Array<3>);",
        "module right;
         pub struct Words { pub payload: real }
         pub struct Chained(integer);
         pub struct Array(integer);
         pub struct Applied(real);",
    ];
    for _ in 0..2 {
        let mut sink = DiagnosticSink::default();
        let mut modules: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect();
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let functions = FunctionIndex::new(&resolved);
        assert_eq!(
            array_families(&modules, &functions)
                .into_iter()
                .filter_map(|family| functions.nominal_type_key(family))
                .collect::<std::collections::HashSet<_>>(),
            [
                "left::Words",
                "left::Chained",
                "left::Array",
                "left::Applied"
            ]
            .into_iter()
            .map(str::to_string)
            .collect::<std::collections::HashSet<_>>(),
        );
        sources.reverse();
    }
}

#[test]
fn nominal_array_layouts_keep_scalar_elements_and_packed_enum_metadata() {
    let mut sink = DiagnosticSink::default();
    let mut modules = vec![
        crate::syntax::parse_module(
            FileId(0),
            "module model;
         enum Digit { '0' = 5, '1' = 17 }
         type TextStorage = [Char; 9..7];
         type NumberStorage = [integer; 6..4];
         type RateStorage = [real; 12..10];
         type DigitStorage = [Digit; 7..5];
         #[vector] struct Digits(DigitStorage);
         struct DigitChain(Digits);
         #[vector] struct Store<N: integer>([Digit; N]);
         struct Applied(Store<3>);
         entity Top { text: TextStorage in, numbers: NumberStorage in,
                      rates: RateStorage in, digits: DigitChain in, applied: Applied in }",
            &mut sink,
        ),
        crate::syntax::parse_module(
            FileId(1),
            "module other; pub enum Digit { A = 31, B = 49 }",
            &mut sink,
        ),
    ];
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    let mut checked = 0;
    for item in &modules[0].items {
        let ast::Item::Struct(structure) = item else {
            continue;
        };
        if !structure.params.params.is_empty() {
            continue;
        }
        let owner = resolved.declared(structure.name.span).unwrap();
        let layout = &design.type_layouts[&owner];
        let expected_range = match structure.name.text.as_str() {
            "Digits" | "DigitChain" => LayoutRange { left: 7, right: 5 },
            "Applied" => LayoutRange { left: 0, right: 2 },
            name => panic!("unexpected structure {name}"),
        };
        assert!(
            matches!(&layout.kind, LayoutKind::Packed {
                width: 3,
                range: Some(range),
                element_enum: Some(element), ..
            } if element == "model::Digit" && range == &expected_range),
            "{layout:?}"
        );
        checked += 1;
    }
    assert_eq!(checked, 3);
    for (name, range, domain, element_width) in [
        (
            "text",
            LayoutRange { left: 9, right: 7 },
            ScalarDomain::Character,
            32,
        ),
        (
            "numbers",
            LayoutRange { left: 6, right: 4 },
            ScalarDomain::Integer,
            64,
        ),
        (
            "rates",
            LayoutRange {
                left: 12,
                right: 10,
            },
            ScalarDomain::Real,
            64,
        ),
    ] {
        let layout = &design.source_layouts[&format!("Top.{name}")];
        let LayoutKind::Array {
            range: actual,
            element,
        } = &layout.kind
        else {
            panic!("ordinary arrays must keep their scalar elements: {layout:?}")
        };
        assert_eq!(*actual, Some(range));
        assert_eq!(layout.packed_width(), Some(element_width * 3));
        assert!(
            matches!(&element.kind, LayoutKind::Scalar {
                width, domain: actual_domain, ..
            } if *width == element_width && actual_domain == &domain),
            "{element:?}"
        );
    }
}

#[test]
/// An operator with same-leaf operand types selects the resolved overload.
fn equal_operator_operand_leaves_select_the_resolved_overload() {
    let sources = [
        ("module common; pub struct Acc(integer);", FileId(0)),
        ("module a; pub struct Token(integer);", FileId(1)),
        ("module b; pub struct Token(integer);", FileId(2)),
        (
            "module ops; \
                 impl Add<a::Token, integer> for common::Acc { \
                   fn add(rhs: a::Token) -> integer { return 11; } \
                 } \
                 impl Add<b::Token, integer> for common::Acc { \
                   fn add(rhs: b::Token) -> integer { return 22; } \
                 }",
            FileId(3),
        ),
        (
            "module user; entity Top { left: integer out, right: integer out } \
                 impl Top { \
                   let acc: common::Acc; let a_token: a::Token; let b_token: b::Token; \
                   left = acc + a_token; right = acc + b_token; \
                 }",
            FileId(4),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );

    let driven = |suffix: &str| {
        let target = design
            .signals
            .iter()
            .position(|signal| signal.path.ends_with(suffix))
            .expect("missing driven output") as u32;
        design
            .drivers
            .iter()
            .find(|driver| driver.target == SignalId(target))
            .map(|driver| driver.expr.clone())
    };
    let left = driven(".left");
    let right = driven(".right");
    assert!(matches!(left, Some(Expr::Const(11))), "left: {left:#?}");
    assert!(matches!(right, Some(Expr::Const(22))), "right: {right:#?}");
}

#[test]
/// Module constants with the same leaf name lower their own values.
fn equal_module_constant_leaves_lower_the_resolved_values() {
    let sources = [
        ("module a; pub const VALUE: integer = 11;", FileId(0)),
        ("module b; pub const VALUE: integer = 22;", FileId(1)),
        (
            "module user; entity Top { left: integer out, right: integer out } \
                 impl Top { left = a::VALUE; right = b::VALUE; }",
            FileId(2),
        ),
    ];
    let mut sink = DiagnosticSink::new();
    let mut modules: Vec<Module> = sources
        .iter()
        .map(|(source, file)| crate::syntax::parse_module(*file, source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let typed = crate::types::check(&modules, &resolved, &mut sink);
    let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
    let design = lower(&modules, &resolved, &hierarchy, &mut sink);
    assert_eq!(
        sink.error_count(),
        0,
        "diagnostics: {:#?}",
        sink.diagnostics()
    );

    let driven = |path: &str| {
        let signal = design
            .signals
            .iter()
            .position(|signal| signal.path == path)
            .expect("missing output signal") as u32;
        design
            .drivers
            .iter()
            .find(|driver| driver.target == SignalId(signal))
            .map(|driver| driver.expr.clone())
    };
    assert!(matches!(driven("Top.left"), Some(Expr::Const(11))));
    assert!(matches!(driven("Top.right"), Some(Expr::Const(22))));
}

#[test]
/// A ranged module constant keeps its qualified width identity.
fn module_range_constant_keeps_its_qualified_width_identity() {
    let design = lower_src(
        "module core::widths;
             struct Bounds { pub left: integer, pub right: integer }
             attr lang for Bounds = \"range\";
             const SPAN: range = 7..0; \
             entity Top { len: integer out } \
             impl Top { let bits: unsigned<SPAN>; len = bits::length; }",
    );
    let bits = design
        .signals
        .iter()
        .find(|signal| signal.path == "Top.bits")
        .expect("missing range-sized signal");
    assert_eq!(bits.width, 8);

    let len = design
        .signals
        .iter()
        .position(|signal| signal.path == "Top.len")
        .expect("missing length output") as u32;
    assert!(matches!(
        design
            .drivers
            .iter()
            .find(|driver| driver.target == SignalId(len))
            .map(|driver| &driver.expr),
        Some(Expr::Const(8))
    ));
}

#[test]
fn evaluated_hardware_ranges_keep_identity_and_endpoint_order() {
    let sources = [
        "module core::range_fixture;
         pub struct Bounds { pub left: integer, pub right: integer }
         attr lang for Bounds = \"range\";",
        "module first;
         fn backwards() -> range { return 7..5; }
         pub const SPAN: range = backwards();",
        "module second; pub const SPAN: range = 2..5;",
        "module user;
         use first::SPAN;
         const ALIAS: range = SPAN;
         entity Child<N: integer> {}
         impl<W: integer> Child<W> {
             const WINDOW: range = (W + 2)..W;
             let samples: [integer; WINDOW];
         }
         entity Top {}
         impl Top {
             let descending: [integer; ALIAS];
             let ascending: [integer; second::SPAN];
             let small: Child<3> = {};
             let large: Child<10> = {};
         }",
    ];
    for reversed in [false, true] {
        let mut sink = DiagnosticSink::new();
        let mut modules: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                crate::syntax::parse_module(FileId(index as u32), source, &mut sink)
            })
            .collect();
        if reversed {
            modules.reverse();
        }
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let typed = crate::types::check(&modules, &resolved, &mut sink);
        let hierarchy = crate::elab::elaborate(&modules, &resolved, &typed, &mut sink);
        let design = lower(&modules, &resolved, &hierarchy, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        for (path, left, right) in [
            ("Top.descending", 7, 5),
            ("Top.ascending", 2, 5),
            ("Top.small.samples", 5, 3),
            ("Top.large.samples", 12, 10),
        ] {
            assert_eq!(
                design.source_layouts[path].index_range(),
                Some(LayoutRange { left, right })
            );
        }
    }
}

#[test]
/// A labelled generate names its instances' signals through its scope, with
/// the elaborator's rule, so the waveform nests `stages[0]` › `s` and the
/// tree, the IR and the debugger agree on one path.
fn a_labelled_generate_scopes_its_signal_names() {
    let design = lower_src(
        "module m;\n\
         entity Stage { i: Bit in, o: Bit out }\n\
         impl Stage { o = i; }\n\
         entity Top { a: Bit in, y: Bit out }\n\
         impl Top {\n\
           let w: [Bit; 0..2];\n\
           w[0] = a;\n\
           stages: for k in 0..1 { let s: Stage = { .i = w[k], .o = w[k + 1] }; }\n\
           tap: if 1 == 1 { let t: Stage = { .i = w[2], .o = y }; }\n\
         }",
    );
    let names: HashSet<&str> = design.signals.iter().map(|s| s.path.as_str()).collect();
    for path in ["Top.stages[0].s.i", "Top.stages[1].s.o", "Top.tap.t.o"] {
        assert!(names.contains(path), "missing {path} in {names:?}");
    }
}
