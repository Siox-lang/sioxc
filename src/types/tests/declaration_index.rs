use super::*;
use crate::diag::{DiagnosticSink, FileId};
use crate::resolve::declarations::DeclarationIndex;
use crate::syntax::ast::Expr;
use crate::types::consteval::{evaluate, evaluate_value, Reason, Source, Value};

#[test]
fn normalized_indexed_aliases_keep_every_dimension_including_open_elements() {
    let mut sources = [
        "module left;
         pub type Text = [Char]; pub type Word = [Text; 3]; pub type Rows = [Word; 2];",
        "module right;
         pub type Text = [integer]; pub type Word = [Text; 5]; pub type Rows = [Word; 4];",
        "module client;
         fn probe(a: left::Rows, b: right::Rows, c: [left::Text; 7], d: [[Char; 3]; 2]) {}",
    ];
    for _ in 0..2 {
        let (modules, resolved) = parse(&sources);
        let declarations = DeclarationIndex::collect(&resolved, &modules);
        let function = modules
            .iter()
            .flat_map(|module| &module.items)
            .find_map(|item| match item {
                Item::Fn(function) => Some(function),
                _ => None,
            })
            .unwrap();
        for (parameter, (shape, element)) in function.params.iter().zip([
            ("[[[Char]; 3]; 2]", "Char"),
            ("[[[integer]; 5]; 4]", "integer"),
            ("[[Char]; 7]", "Char"),
            ("[[Char; 3]; 2]", "Char"),
        ]) {
            let normalized = declarations
                .normalize_type(parameter.ty.as_ref().unwrap())
                .unwrap();
            assert_eq!(crate::syntax::pretty::type_str(&normalized), shape);
            let mut base = normalized.as_ref();
            while let Type::Indexed { base: inner, .. } = base {
                base = inner;
            }
            let Type::Path(path) = base else {
                panic!("source element type")
            };
            assert_eq!(resolved.resolved(path.span), resolved.builtin(element));
        }
        sources.reverse();
    }
}

#[test]
fn applied_field_contracts_share_inherited_owners_and_lexical_arguments() {
    let mut sources = [
        "module left;
         pub const N: integer = 99;
         pub struct Leaf { pub value: integer }
         pub struct Base<T, N: integer> { pub data: [T; N], pub token: Leaf }
         pub struct Derived<T, N: integer>(Base<T, N>);
         pub type Packet = Derived<integer, 5>;
         view Source<T, N: integer> for Derived<T, N> { data out, token out }
         fn probe(a: Base<integer, 2>, b: Packet,
                  c: Derived<N = 4, T = integer>, d: Packet Source) {}",
        "module right;
         pub struct Leaf { pub value: real }
         pub struct Base<T, N: integer> { pub data: [T; N], pub token: Leaf }
         pub struct Derived<T, N: integer>(Base<T, N>);
         fn probe(a: Derived<integer, 7>) {}",
    ];
    for _ in 0..2 {
        let (modules, resolved) = parse(&sources);
        let declarations = DeclarationIndex::collect(&resolved, &modules);
        let mut leaves = Vec::new();
        for module in &modules {
            let left = module.path.segments[0].text == "left";
            let structure = |name| {
                module
                    .items
                    .iter()
                    .find_map(|item| match item {
                        Item::Struct(structure) if structure.name.text == name => Some(structure),
                        _ => None,
                    })
                    .unwrap()
            };
            let base = structure("Base");
            let base_id = resolved.declared(base.name.span).unwrap();
            let derived = resolved.declared(structure("Derived").name.span).unwrap();
            let (owner, field) = declarations.field_declaration(derived, "data").unwrap();
            assert_eq!(owner, base_id);
            assert!(std::ptr::eq(field, &base.fields[0]));
            let (_, token) = declarations.field_declaration(derived, "token").unwrap();
            assert!(std::ptr::eq(token, &base.fields[1]));
            let Item::Fn(function) = module.items.last().unwrap() else {
                panic!("probe")
            };
            for (parameter, width) in
                function
                    .params
                    .iter()
                    .zip(if left { vec![2, 5, 4, 5] } else { vec![7] })
            {
                let ty = parameter.ty.as_ref().unwrap();
                let field_ty = declarations.field_type(ty, "data").unwrap();
                let Type::Indexed {
                    base,
                    index: Some(index),
                    ..
                } = field_ty.as_ref()
                else {
                    panic!("array field")
                };
                assert_eq!(
                    declarations.scalar_type_id(base),
                    resolved.builtin("integer")
                );
                assert_eq!(evaluate(index, &Source::new(&declarations), 0), Ok(width));
                let token = declarations.field_type(ty, "token").unwrap();
                let leaf = resolved.declared(structure("Leaf").name.span).unwrap();
                assert_eq!(declarations.scalar_type_id(&token), Some(leaf));
                leaves.push(leaf);
                assert!(declarations.field_type(ty, "absent").is_none());
            }
        }
        assert_eq!(
            leaves
                .into_iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            2,
            "same-named fields retain module owners"
        );
        sources.reverse();
    }
}

fn parse(sources: &[&str]) -> (Vec<Module>, Resolved) {
    let mut sink = DiagnosticSink::default();
    let mut modules: Vec<_> = sources
        .iter()
        .enumerate()
        .map(|(i, source)| crate::syntax::parse_module(FileId(i as u32), source, &mut sink))
        .collect();
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    (modules, resolved)
}

fn constant<'a>(module: &'a Module, name: &str) -> &'a ConstDecl {
    module
        .items
        .iter()
        .find_map(|item| match item {
            Item::Const(declaration) if declaration.name.text == name => Some(declaration),
            _ => None,
        })
        .unwrap()
}

#[test]
fn borrowed_view_contracts_keep_overloads_aliases_and_module_identity() {
    let mut sources = [
        "module left;
         struct Bus<T> { pub data: T, pub ready: integer }
         struct Queue { pub data: integer, pub ready: integer }
         type Words = Bus<integer>;
         view Source<T> for Bus<T> { data out, ready in }
         view Source for Queue { data in, ready out }
         view Mirror for Words { data out, ready in }
         type Linked = Words Mirror;
         fn probe(bus: Bus<integer> Source, queue: Queue Source,
                  alias: Words Mirror, linked: Linked, array: [Words; 2] Mirror) {}",
        "module right;
         struct Bus<T> { pub data: T, pub ready: integer }
         view Source<T> for Bus<T> { data in, ready out }
         fn probe(bus: Bus<real> Source) {}",
    ];
    for _ in 0..2 {
        let (modules, resolved) = parse(&sources);
        let index = DeclarationIndex::collect(&resolved, &modules);
        let mut groups = Vec::new();
        for module in &modules {
            let left = module.path.segments[0].text == "left";
            let views: Vec<_> = module
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::View(view) => Some(view),
                    _ => None,
                })
                .collect();
            for view in &views {
                let id = resolved.declared(view.name.span).unwrap();
                assert!(std::ptr::eq(index.view(id).unwrap(), *view));
                assert!(std::ptr::eq(&index.view(id).unwrap().target, &view.target));
            }
            let source = resolved.declared(views[0].name.span).unwrap();
            groups.push(resolved.view_group(source).unwrap());
            if left {
                let second = resolved.declared(views[1].name.span).unwrap();
                assert_ne!(source, second);
                assert_eq!(resolved.view_group(source), resolved.view_group(second));
                assert!(index.unique_view_target(source).is_none());
                assert!(index.unique_view_target(second).is_none());
            } else {
                assert!(std::ptr::eq(
                    index.unique_view_target(source).unwrap(),
                    &views[0].target
                ));
            }
            let Item::Fn(probe) = module.items.last().unwrap() else {
                panic!("probe");
            };
            for parameter in &probe.params {
                let ty = parameter.ty.as_ref().unwrap();
                let (id, view) = index.applied_view(ty).unwrap_or_else(|| {
                    panic!("resolved applied view for {:?}: {ty:?}", parameter.name)
                });
                assert!(views.iter().any(|original| std::ptr::eq(*original, view)));
                assert!(std::ptr::eq(index.view(id).unwrap(), view));
                let owner = index.view_target_id(&view.target).unwrap();
                let expected = if parameter.name.as_ref().unwrap().text == "queue" {
                    "Queue"
                } else {
                    "Bus"
                };
                assert_eq!(resolved.def(owner).unwrap().name, expected);
                assert_eq!(
                    resolved.def(owner).unwrap().module,
                    resolved.def(id).unwrap().module
                );
                let fields = &index.view(id).unwrap().fields;
                assert!(std::ptr::eq(fields.as_ptr(), view.fields.as_ptr()));
                assert_eq!(
                    view.fields[0].dir,
                    if left && expected == "Bus" {
                        Direction::Out
                    } else {
                        Direction::In
                    }
                );
            }
        }
        assert_ne!(
            groups[0], groups[1],
            "module-local overload groups cannot merge"
        );
        assert!(index
            .unique_view_target(resolved.builtin("integer").unwrap())
            .is_none());
        sources.reverse();
    }
}

#[test]
fn view_duplicates_compare_normalized_backing_identity() {
    let (modules, resolved) = parse(&["module duplicate;
         struct Bus { pub data: integer }
         type Alias = Bus;
         view Source for Bus { data out }
         view Source for Alias { data out }"]);
    let mut sink = DiagnosticSink::default();
    let mut checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    checker.collect(&modules);
    drop(checker);
    assert_eq!(sink.error_count(), 1, "{:?}", sink.diagnostics());
    assert_eq!(sink.diagnostics()[0].code, Some(codes::DUPLICATE_ITEM));
}

#[test]
fn borrowed_struct_classification_and_array_bases_keep_aliases_labels_and_scope() {
    let mut sources = [
        "module left;
         pub enum Level { Low = 9, High = 21 }
         pub type Storage = [Level; 9..7];
         #[vector] pub struct Words(Storage);
         pub struct Chained(Words);
         #[vector] pub struct Generic<N: integer>([Level; N]);
         pub struct Applied(Generic<3>);
         pub struct Packet { pub payload: integer }
         pub struct Scalar(integer);
         pub struct Empty {}
         pub type EmptyAlias = Empty;
         fn probe(words: Words, chained: Chained, applied: Applied,
                  packet: Packet, scalar: Scalar, empty: EmptyAlias) {}",
        "module right;
         pub enum Level { Low = 4, High = 13 }
         #[vector] pub struct Words([Level; 4..2]);
         pub struct Chained(Words);
         pub struct Packet { pub payload: real }
         pub struct Scalar(real);
         pub struct Empty { pub data: real }
         pub type EmptyAlias = Empty;
         fn probe(words: Words, chained: Chained, packet: Packet,
                  scalar: Scalar, empty: EmptyAlias) {}",
    ];
    for _ in 0..2 {
        let (modules, resolved) = parse(&sources);
        let mut sink = DiagnosticSink::default();
        let mut checker = Checker::new(
            &mut sink,
            &resolved,
            &modules,
            crate::types::Typed::default(),
        );
        checker.collect(&modules);
        for module in &modules {
            let left = module.path.segments[0].text == "left";
            let Item::Fn(probe) = module.items.last().unwrap() else {
                panic!("probe")
            };
            for parameter in &probe.params {
                let name = parameter.name.as_ref().unwrap().text.as_str();
                let declared = parameter.ty.as_ref().unwrap();
                let checked = checker.ast_ty(declared);
                assert!(checker.is_struct_ty(&checked), "{name}");
                let representation = checker.declarations.array_representation(declared);
                match name {
                    "words" | "chained" => {
                        assert!(matches!(
                            representation,
                            Some(std::borrow::Cow::Borrowed(_))
                        ));
                        let level = module
                            .items
                            .iter()
                            .find_map(|item| match item {
                                Item::Enum(level) => resolved.declared(level.name.span),
                                _ => None,
                            })
                            .unwrap();
                        let element = Ty::named(level);
                        assert!(!checker.is_struct_ty(&element));
                        let family = checker.declarations.scalar_type_id(declared).unwrap();
                        let array_owner = checker.declarations.scalar_type_id(declared).unwrap();
                        assert_eq!(checker.array_elements.get(&array_owner), Some(&level));
                        assert_eq!(
                            checked,
                            Ty::Array {
                                elem: Box::new(element),
                                family: Some(family),
                                len: 3,
                                low: if left { 7 } else { 2 },
                            }
                        );
                        let structure = module
                            .items
                            .iter()
                            .find_map(|item| match item {
                                Item::Struct(structure) if structure.name.text == "Words" => {
                                    Some(structure)
                                }
                                _ => None,
                            })
                            .unwrap();
                        let base = checker
                            .declarations
                            .normalize_type(structure.base.as_ref().unwrap())
                            .unwrap();
                        assert!(std::ptr::eq(
                            representation.as_ref().unwrap().as_ref(),
                            base.as_ref()
                        ));
                        let internal = Type::Path(Path {
                            segments: vec![structure.name.clone()],
                            span: structure.name.span,
                        });
                        assert!(resolved.resolved(structure.name.span).is_none());
                        let internal_representation = checker
                            .declarations
                            .array_representation(&internal)
                            .unwrap();
                        assert!(std::ptr::eq(
                            internal_representation.as_ref(),
                            base.as_ref()
                        ));
                    }
                    "applied" => {
                        assert!(matches!(representation, Some(std::borrow::Cow::Owned(_))));
                        let Type::Indexed { base, .. } = representation.as_ref().unwrap().as_ref()
                        else {
                            panic!("{representation:?}")
                        };
                        assert_eq!(
                            checked,
                            Ty::Array {
                                elem: Box::new(checker.ast_ty(base)),
                                family: checker.declarations.scalar_type_id(declared),
                                len: 3,
                                low: 0,
                            }
                        );
                    }
                    "empty" => {
                        assert!(representation.is_none());
                        checker.check_storable(declared);
                    }
                    _ => assert!(representation.is_none()),
                }
            }
        }
        assert!(!checker.is_struct_ty(&Ty::Integer));
        let missing = Span::new(FileId(u32::MAX), 0..5);
        assert!(
            checker
                .declarations
                .array_representation(&Type::Path(Path {
                    segments: vec![Ident {
                        text: "Words".into(),
                        span: missing
                    }],
                    span: missing,
                }))
                .is_none(),
            "a familiar spelling must not replace missing identity"
        );
        assert!(!checker.is_struct_ty(&Ty::Array {
            elem: Box::new(Ty::Integer),
            family: None,
            len: 3,
            low: 7,
        }));
        assert_eq!(
            checker.sink.error_count(),
            1,
            "{:?}",
            checker.sink.diagnostics()
        );
        let error = checker
            .sink
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
            .unwrap();
        assert_eq!(error.code, Some(codes::TYPE_MISMATCH));
        assert!(error.message.contains("Empty") && error.message.contains("no fields"));
        sources.reverse();
    }
}

#[test]
fn borrowed_array_representations_stop_at_invalid_source_cycles() {
    for source in [
        "module invalid;
         struct Left(Right); struct Right(Left);
         fn probe(value: Left) {}",
        "module invalid;
         struct Loop<T>(Loop<T>);
         fn probe(value: Loop<integer>) {}",
        "module invalid;
         type Left = Right; type Right = Left;
         fn probe(value: Left) {}",
    ] {
        let mut sink = DiagnosticSink::default();
        let mut modules = vec![crate::syntax::parse_module(FileId(0), source, &mut sink)];
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let errors = sink.error_count();
        assert!(
            errors > 0,
            "a malformed cycle needs its resolver diagnostic"
        );
        let mut checker = Checker::new(
            &mut sink,
            &resolved,
            &modules,
            crate::types::Typed::default(),
        );
        checker.collect(&modules);
        let Item::Fn(probe) = modules[0].items.last().unwrap() else {
            panic!("probe")
        };
        let declared = probe.params[0].ty.as_ref().unwrap();
        assert!(checker
            .declarations
            .array_representation(declared)
            .is_none());
        assert!(checker.array_families.is_empty());
        assert!(checker.array_elements.is_empty());
        for (_, structure) in checker.declarations.structures() {
            assert!(structure.base.is_some(), "never erase the source cycle");
        }
        assert_eq!(checker.sink.error_count(), errors);
    }
}

#[test]
fn borrowed_struct_fields_stop_at_array_storage_instead_of_its_element() {
    let (modules, resolved) = parse(&["module model;
        struct Record { pub value: integer }
        type Storage = [Record];
        #[vector] struct Family(Storage);
        struct Chained(Family);"]);
    let mut sink = DiagnosticSink::default();
    let mut checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    checker.collect(&modules);
    for item in &modules[0].items {
        let Item::Struct(structure) = item else {
            continue;
        };
        let owner = resolved.declared(structure.name.span).unwrap();
        if structure.name.text == "Record" {
            assert_eq!(checker.struct_field_count(owner), Some(1));
            assert!(checker.field_decl_ty(owner, "value").is_some());
        } else {
            assert_eq!(checker.struct_field_count(owner), Some(0));
            assert!(checker.base_struct_fields_of(owner).is_empty());
            assert!(checker.field_decl_ty(owner, "value").is_none());
            assert!(checker.field_visibility_for(owner, "value").is_none());
        }
    }
    assert!(
        !checker.sink.has_errors(),
        "{:?}",
        checker.sink.diagnostics()
    );
}

#[test]
fn field_contracts_borrow_resolved_source_without_legacy_struct_maps() {
    let mut sources = [
        "module left;
         pub struct Base { pub value: [integer; 7..5], pub samples: [real; 2] }
         pub type Alias = Base;
         pub struct Derived(Alias);
         pub struct Generic<T> { pub item: T }
         pub struct GenericDerived(Generic<integer>);",
        "module right;
         pub struct Base { pub value: real }
         pub struct Derived(Base);",
    ];
    for _ in 0..2 {
        let (modules, resolved) = parse(&sources);
        let mut sink = DiagnosticSink::default();
        let mut checker = Checker::new(
            &mut sink,
            &resolved,
            &modules,
            crate::types::Typed::default(),
        );
        checker.collect(&modules);
        for module in &modules {
            let structure = |name: &str| {
                module
                    .items
                    .iter()
                    .find_map(|item| match item {
                        Item::Struct(structure) if structure.name.text == name => Some(structure),
                        _ => None,
                    })
                    .unwrap()
            };
            let owner = |name| resolved.declared(structure(name).name.span).unwrap();
            let base = structure("Base");
            for name in ["Base", "Derived"] {
                let declared = checker.field_decl_ty(owner(name), "value").unwrap();
                assert!(std::ptr::eq(declared, &base.fields[0].ty));
                let expected = match module.path.segments[0].text.as_str() {
                    "left" => Ty::Array {
                        elem: Box::new(Ty::Integer),
                        len: 3,
                        family: None,
                        low: 5,
                    },
                    "right" => Ty::Real,
                    other => panic!("unexpected module {other}"),
                };
                assert_eq!(checker.ast_ty(declared), expected);
                assert_eq!(
                    checker.struct_field_count(owner(name)),
                    Some(base.fields.len())
                );
                assert_eq!(
                    checker.base_struct_fields_of(owner(name)),
                    base.fields
                        .iter()
                        .map(|field| field.name.text.clone())
                        .collect::<Vec<_>>()
                );
                let visibility = checker.field_visibility_for(owner(name), "value").unwrap();
                assert!(visibility.is_pub);
                assert_eq!(visibility.span, base.fields[0].name.span);
                assert_eq!(visibility.owner, Some((owner("Base"), None)));
                assert!(checker.field_decl_ty(owner(name), "missing").is_none());
            }
            if module.path.segments[0].text == "left" {
                let generic = structure("Generic");
                assert!(std::ptr::eq(
                    checker
                        .field_decl_ty(owner("GenericDerived"), "item")
                        .unwrap(),
                    &generic.fields[0].ty,
                ));
                assert!(std::ptr::eq(
                    checker.field_decl_ty(owner("Derived"), "samples").unwrap(),
                    &base.fields[1].ty,
                ));
            }
        }
        assert!(checker.field_decl_ty(DefId(u32::MAX), "value").is_none());
        sources.reverse();
    }
}

#[test]
fn borrowed_field_contracts_stop_on_invalid_base_cycles() {
    let mut sink = DiagnosticSink::default();
    let mut modules = vec![crate::syntax::parse_module(
        FileId(0),
        "module model; struct Left(Right); struct Right(Left);",
        &mut sink,
    )];
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    assert!(sink.has_errors());
    let mut checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    checker.collect(&modules);
    for item in &modules[0].items {
        let Item::Struct(structure) = item else {
            continue;
        };
        let owner = resolved.declared(structure.name.span).unwrap();
        assert!(checker.field_decl_ty(owner, "missing").is_none());
        assert!(checker.field_visibility_for(owner, "missing").is_none());
        assert!(checker.struct_field_count(owner).is_none());
        assert!(checker.base_struct_fields_of(owner).is_empty());
    }
}

#[test]
fn const_context_pure_scalar_locals_and_assignments_follow_execution_order() {
    let (modules, resolved) = parse(&[
        "module model;
         type Count = integer;
         fn calculate(seed: integer) -> Count {
             seed = seed + 1;
             let result: Count = seed;
             if true { let extra: integer = 5; result = result + extra; }
             result = result * 2;
             return result;
         }
         const RESULT: integer = calculate(8);",
        "module core::primitive;
         pub enum Decision { false = 5, true = 17 }
         attr lang for Decision = \"bool\";",
    ]);
    let declarations = DeclarationIndex::collect(&resolved, &modules);
    assert_eq!(
        evaluate(&constant(&modules[0], "RESULT").value, &declarations, 0),
        Ok(28)
    );
}

#[test]
fn scalar_calls_do_not_erase_non_scalar_local_declarations() {
    for ty in ["real", "natural", "[integer; 3]", "[integer; 1..3]"] {
        let source = format!(
            "module model;
             type Local = {ty};
             fn discard(value: integer) -> integer {{
                 let local: Local = value;
                 return 3;
             }}
             const RESULT: integer = discard(7);"
        );
        let (modules, resolved) = parse(&[&source]);
        let declarations = DeclarationIndex::collect(&resolved, &modules);
        assert_eq!(
            evaluate(&constant(&modules[0], "RESULT").value, &declarations, 0)
                .unwrap_err()
                .reason,
            Reason::Unsupported,
            "{ty}"
        );
    }
}

#[test]
fn const_context_pure_scalar_locals_keep_lexical_shadowing() {
    let (modules, resolved) = parse(&[
        "module model;
         const result: integer = 100;
         fn identity(value: integer) -> integer { return value; }
         fn calculate() -> integer {
             let result: integer = 7;
             if true { let result: integer = 30; result = result + 1; }
             return identity(result);
         }
         const RESULT: integer = calculate();",
        "module core::primitive;
         pub enum Decision { false = 5, true = 17 }
         attr lang for Decision = \"bool\";",
    ]);
    let declarations = DeclarationIndex::collect(&resolved, &modules);
    assert_eq!(
        evaluate(&constant(&modules[0], "RESULT").value, &declarations, 0),
        Ok(7)
    );
}

#[test]
fn const_context_pure_scalar_locals_retain_enum_literal_context() {
    let (modules, resolved) = parse(&[
        "module model;
         use core::primitive::Decision;
         enum Code { 'L' = 9, 'H' }
         fn calculate() -> integer {
             let chosen: Code = 'L';
             chosen = 'H';
             let flag: Decision = false;
             if flag { return 99; }
             return integer(chosen);
         }
         const RESULT: integer = calculate();",
        "module core::primitive;
         pub enum Decision { false = 5, true = 17 }
         attr lang for Decision = \"bool\";",
    ]);
    let declarations = DeclarationIndex::collect(&resolved, &modules);
    let enums = crate::types::enum_values::EnumValues::collect(&declarations);
    let environment = crate::types::consteval::Source::new(&declarations).with_enums(&enums);
    assert_eq!(
        evaluate(&constant(&modules[0], "RESULT").value, &environment, 0),
        Ok(10)
    );
}

#[test]
fn const_context_pure_scalar_recursive_calls_do_not_capture_caller_locals() {
    let (modules, resolved) = parse(&[
        "module model;
         fn recursive(remaining: integer) -> integer {
             if remaining == 0 { return stored; }
             let stored: integer = 7;
             return recursive(remaining - 1);
         }
         const RESULT: integer = recursive(1);",
        "module core::primitive;
         pub enum Decision { false = 5, true = 17 }
         attr lang for Decision = \"bool\";",
    ]);
    let declarations = DeclarationIndex::collect(&resolved, &modules);
    assert_eq!(
        evaluate(&constant(&modules[0], "RESULT").value, &declarations, 0)
            .unwrap_err()
            .reason,
        Reason::UnknownConstant
    );
}

#[test]
fn const_context_pure_scalar_receiver_locals_retain_self_type() {
    let (modules, resolved) = parse(&["module model;
         enum Code { 'L' = 9, 'H' }
         impl Code {
             pub fn code() -> integer {
                 let selected: Self = 'L';
                 selected = 'H';
                 return integer(selected);
             }
         }
         fn calculate(value: Code) -> integer { return value.code(); }
         const RESULT: integer = calculate('L');"]);
    let declarations = DeclarationIndex::collect(&resolved, &modules);
    let enums = crate::types::enum_values::EnumValues::collect(&declarations);
    let environment = crate::types::consteval::Source::new(&declarations).with_enums(&enums);
    assert_eq!(
        evaluate(&constant(&modules[0], "RESULT").value, &environment, 0),
        Ok(10)
    );
}

/// A local without a value has its type's default, and a part of one can be
/// written, as in hardware and in a process.
#[test]
fn const_context_locals_start_at_their_default_and_take_writes_to_a_part() {
    for (body, expected) in [
        ("let value: integer; return value;", 0),
        (
            "let r: [integer; 3]; r[1] = 4; r[2] = r[1] + 1; return r[0] + r[1] * 10 + r[2];",
            45,
        ),
        (
            "let p: Pair; p.b[1] = 7; p.a = p.b[1] + 1; return p.a * 10 + p.b[1] + p.b[0];",
            87,
        ),
    ] {
        let source = format!(
            "module model; struct Pair {{ pub a: integer, pub b: [integer; 2] }}
            fn calculate() -> integer {{ {body} }}
            const RESULT: integer = calculate();"
        );
        let (modules, resolved) = parse(&[&source]);
        let declarations = DeclarationIndex::collect(&resolved, &modules);
        assert_eq!(
            evaluate(&constant(&modules[0], "RESULT").value, &declarations, 0),
            Ok(expected),
            "{body}"
        );
    }
}

#[test]
fn const_context_pure_scalar_locals_reject_nonlocal_and_delayed_writes() {
    for body in [
        "TARGET = 2; return TARGET;",
        "let value: integer = 1; value = 2 after 1; return value;",
    ] {
        let source = format!(
            "module model; const TARGET: integer = 7;
            fn calculate() -> integer {{ {body} }}
            const RESULT: integer = calculate();"
        );
        let (modules, resolved) = parse(&[&source]);
        let declarations = DeclarationIndex::collect(&resolved, &modules);
        assert_eq!(
            evaluate(&constant(&modules[0], "RESULT").value, &declarations, 0)
                .unwrap_err()
                .reason,
            Reason::Unsupported,
            "{body}"
        );
    }
}

#[test]
fn const_context_registered_boolean_conditions_are_available_to_integer_queries() {
    let (modules, resolved) = parse(&[
        "module model;
        fn choose() -> integer {
            if 2 > 4 { return 99; }
            if 2 < 4 { return 3; }
            return 1;
        }
        const RESULT: integer = choose();",
        "module core::primitive;
        pub enum Decision { false = 5, true = 17 }
        attr lang for Decision = \"bool\";",
    ]);
    let declarations = DeclarationIndex::collect(&resolved, &modules);
    assert_eq!(
        evaluate(&constant(&modules[0], "RESULT").value, &declarations, 0),
        Ok(3)
    );
}

#[test]
fn const_context_checker_queries_use_shared_enum_encodings() {
    let (modules, resolved) = parse(&["module model;
        enum Code { First = 9, Next }
        fn width() -> integer { return integer(Code::Next); }
        const WIDTH: integer = width();"]);
    let mut sink = DiagnosticSink::default();
    let mut checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    checker.collect(&modules);
    assert_eq!(
        checker.const_int(&constant(&modules[0], "WIDTH").value),
        Some(10)
    );
}

#[test]
fn const_context_checker_queries_share_scalar_receiver_methods() {
    let (modules, resolved) = parse(&["module model;
        enum Code { First = 9, Next }
        trait Other { fn code() -> integer; }
        impl Other for Code { fn code() -> integer { return 99; } }
        impl Code { pub fn code() -> integer { return integer(self); } }
        const RESULT: integer = Code::Next.code();"]);
    let mut sink = DiagnosticSink::default();
    let mut checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    checker.collect(&modules);
    assert_eq!(
        checker.const_int(&constant(&modules[0], "RESULT").value),
        Some(10)
    );
}

#[test]
fn const_context_scalar_methods_keep_owner_ids_and_borrow_trait_defaults() {
    let sources = [
        "module left; enum Code { Low = 9, High }
         impl Code { pub fn code() -> integer { return integer(self); } }
         const RESULT: integer = Code::High.code();",
        "module right; enum Code { Low = 3, High }
         trait Inspect { fn code() -> integer { return 17; } }
         impl Inspect for Code {}
         const RESULT: integer = Code::High.code();",
    ];
    for sources in [sources, [sources[1], sources[0]]] {
        let (modules, resolved) = parse(&sources);
        let mut sink = DiagnosticSink::default();
        let mut checker = Checker::new(
            &mut sink,
            &resolved,
            &modules,
            crate::types::Typed::default(),
        );
        checker.collect(&modules);
        for module in &modules {
            let expected = if module.path.segments[0].text == "left" {
                10
            } else {
                17
            };
            assert_eq!(
                checker.const_int(&constant(module, "RESULT").value),
                Some(expected)
            );
        }
    }
}

#[test]
fn enum_contracts_borrow_inherited_variants_by_resolved_owner() {
    let sources = [
        "module left; pub enum Base { Low = 9, High } pub enum Mode(Base);",
        "module right; pub enum Base { Low = 3, High } pub enum Mode(Base);",
    ];
    for sources in [sources, [sources[1], sources[0]]] {
        let (modules, resolved) = parse(&sources);
        let index = DeclarationIndex::collect(&resolved, &modules);
        assert_eq!(index.enumerations().count(), 4);
        let mut owners = Vec::new();
        for module in &modules {
            let Item::Enum(base) = &module.items[0] else {
                panic!("base")
            };
            let Item::Enum(derived) = &module.items[1] else {
                panic!("derived")
            };
            let base_id = resolved.declared(base.name.span).unwrap();
            let owner = resolved.declared(derived.name.span).unwrap();
            owners.push(owner);
            assert_ne!(owner, base_id);
            assert!(std::ptr::eq(index.enumeration(owner).unwrap(), derived));
            assert_eq!(index.enum_base(owner), Some(base_id));
            let variants = index.enum_variants(owner).unwrap();
            assert_eq!(variants.len(), 2);
            for ((id, actual), expected) in variants.iter().zip(&base.variants) {
                assert_eq!(Some(*id), resolved.declared(expected.name.span));
                assert!(std::ptr::eq(*actual, expected));
            }
        }
        assert_ne!(owners[0], owners[1]);
    }
}

#[test]
fn checker_enum_domains_share_inherited_members_even_when_values_are_unknown() {
    let sources = [
        "module left;
         extern \"C\" { fn runtime() -> integer; }
         pub enum Base { Low = runtime(), High }
         pub type Alias = Base;
         pub enum Mode(Alias);
         pub enum Top(Mode);",
        "module right;
         pub enum Base { Low = 3, High }
         pub enum Mode(Base);
         pub enum Top(Mode);",
    ];
    for sources in [sources, [sources[1], sources[0]]] {
        let (modules, resolved) = parse(&sources);
        let mut sink = DiagnosticSink::default();
        let mut checker = Checker::new(
            &mut sink,
            &resolved,
            &modules,
            crate::types::Typed::default(),
        );
        checker.collect(&modules);
        let mut owners = HashMap::new();
        for (owner, _) in checker.declarations.enumerations() {
            let name = resolved.qualified_name_str(owner).unwrap();
            let members = checker.enum_values.members(owner).unwrap();
            let names = members
                .iter()
                .map(|(member, _)| resolved.def(*member).unwrap().name.clone())
                .collect::<Vec<_>>();
            assert_eq!(
                checker
                    .enum_member_names(owner)
                    .unwrap()
                    .collect::<Vec<_>>(),
                names
            );
            assert_eq!(names, ["Low", "High"]);
            if name.starts_with("left::") {
                assert!(members.iter().all(|(_, value)| value.is_none()));
            }
            owners.insert(name.to_owned(), owner);
        }
        for module in ["left", "right"] {
            let base = Ty::named(owners[&format!("{module}::Base")]);
            let top = Ty::named(owners[&format!("{module}::Top")]);
            assert!(checker.conversion_exists(&base, &top));
            assert!(checker.conversion_exists(&top, &base));
        }
        assert!(!checker.conversion_exists(
            &Ty::named(owners["left::Top"]),
            &Ty::named(owners["right::Top"]),
        ));
        assert!(!checker.conversion_exists(
            &Ty::named(owners["right::Base"]),
            &Ty::named(owners["left::Top"]),
        ));
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    }
}

#[test]
fn checker_struct_conversion_ancestry_uses_normalized_borrowed_declarations() {
    let sources = [
        "module left;
         pub struct Packet { pub value: integer }
         pub type PacketAlias = Packet;
         pub struct Wrapped(PacketAlias);
         pub type WrappedAlias = Wrapped;
         pub struct Top(WrappedAlias);
         pub struct Extended { pub extra: integer }
         pub struct Count(integer);
         pub type CountAlias = Count;
         pub struct DeepCount(CountAlias);",
        "module right;
         pub struct Packet { pub value: integer }
         pub type PacketAlias = Packet;
         pub struct Wrapped(PacketAlias);",
    ];
    for sources in [sources, [sources[1], sources[0]]] {
        let (mut modules, resolved) = parse(&sources);
        let parent = modules
            .iter()
            .flat_map(|module| &module.items)
            .find_map(|item| match item {
                Item::Struct(structure)
                    if resolved.qualified_name_str(resolved.declared(structure.name.span)?)
                        == Some("left::Wrapped") =>
                {
                    structure.base.clone()
                }
                _ => None,
            })
            .unwrap();
        // Source newtypes cannot add fields; exercise this defensive AST boundary directly.
        let extended = modules
            .iter_mut()
            .flat_map(|module| &mut module.items)
            .find_map(|item| match item {
                Item::Struct(structure)
                    if resolved.qualified_name_str(resolved.declared(structure.name.span)?)
                        == Some("left::Extended") =>
                {
                    Some(structure)
                }
                _ => None,
            })
            .unwrap();
        extended.base = Some(parent);
        let mut sink = DiagnosticSink::default();
        let mut checker = Checker::new(
            &mut sink,
            &resolved,
            &modules,
            crate::types::Typed::default(),
        );
        checker.collect(&modules);
        let owners: HashMap<_, _> = modules
            .iter()
            .flat_map(|module| &module.items)
            .filter_map(|item| match item {
                Item::Struct(structure) => {
                    let owner = resolved.declared(structure.name.span).unwrap();
                    Some((
                        resolved.qualified_name_str(owner).unwrap(),
                        Ty::named(owner),
                    ))
                }
                _ => None,
            })
            .collect();
        let packet = &owners["left::Packet"];
        for name in ["left::Wrapped", "left::Top"] {
            assert!(checker.conversion_exists(&owners[name], packet), "{name}");
            assert!(checker.conversion_exists(packet, &owners[name]), "{name}");
            assert!(!checker.conversion_exists(&owners[name], &owners["right::Packet"]));
            assert!(!checker.conversion_exists(&owners["right::Packet"], &owners[name]));
        }
        assert!(checker.conversion_exists(packet, &owners["left::Extended"]));
        assert!(!checker.conversion_exists(&owners["left::Extended"], packet));
        for name in ["left::Count", "left::DeepCount"] {
            assert!(checker.conversion_exists(&owners[name], &Ty::Integer));
            assert!(checker.conversion_exists(&Ty::Integer, &owners[name]));
            assert!(!checker.conversion_exists(&owners[name], &Ty::Natural));
            assert!(!checker.conversion_exists(&Ty::Real, &owners[name]));
        }
        assert!(!checker.conversion_exists(&owners["right::Wrapped"], packet));
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    }
}

#[test]
fn conversion_targets_keep_resolved_owners_through_renamed_aliases() {
    let sources = [
        "module left;
         pub enum Mode { Low = 9, High = 17 }
         pub type Alias = Mode;",
        "module right;
         pub entity Mode {}
         pub type Alias = Mode;",
        "module caller;
         use Local = left::Alias;
         use Remote = right::Alias;
         type RemoteGroup = [Remote; 2];
         type Numbers = [integer; 2];
         type Modes = [Local; 2];
         const ENUM: Local = Local();
         const ENTITY: Remote = Remote();
         const GROUP: RemoteGroup = RemoteGroup();
         const ARRAY: Numbers = Numbers();
         const VARIANT: Local = Local::High;
         const NOT_VARIANT: Local = Modes::High;
         const DEFAULT: Local = Local::new();
         const NOT_DEFAULT: Remote = Remote::new();
         type Text = [Char; 4];
         const TEXT: Text = Text();
         const NUMBER: integer = integer();",
    ];
    for sources in [sources, [sources[2], sources[1], sources[0]]] {
        let (modules, resolved) = parse(&sources);
        let mut sink = DiagnosticSink::default();
        let mut checker = Checker::new(
            &mut sink,
            &resolved,
            &modules,
            crate::types::Typed::default(),
        );
        checker.collect(&modules);
        let caller = modules
            .iter()
            .find(|module| module.path.segments[0].text == "caller")
            .unwrap();
        let callee = |name| {
            let Expr::Call { callee, .. } = &constant(caller, name).value else {
                panic!("{name} must be a call")
            };
            let Expr::Path(path) = callee.as_ref() else {
                panic!("{name} must name a path")
            };
            path
        };
        let enumeration = checker.ast_ty(&constant(caller, "ENUM").ty);
        assert!(checker.is_enum_ty(&enumeration));
        let variant_value = &constant(caller, "VARIANT").value;
        let Expr::Path(variant_path) = variant_value else {
            panic!("variant path")
        };
        let (owner, variant) = checker.declarations.enum_variant(variant_path).unwrap();
        let Expr::Path(array_variant) = &constant(caller, "NOT_VARIANT").value else {
            panic!("path")
        };
        assert!(checker.declarations.enum_variant(array_variant).is_none());
        assert_eq!(enumeration, Ty::named(owner));
        assert_eq!(checker.type_of(variant_value, &HashMap::new()), enumeration);
        assert_eq!(
            consteval::evaluate_value(
                variant_value,
                &consteval::Source::new(&checker.declarations).with_enums(&checker.enum_values),
                None,
                0
            ),
            Ok(consteval::Value::Variant { owner, variant })
        );
        assert_eq!(
            checker.conversion_ty(callee("ENUM")),
            Some(enumeration.clone())
        );
        assert_eq!(
            checker.associated_conversion_ty(callee("DEFAULT")),
            Some(enumeration)
        );
        assert!(checker.callee_is_declared(callee("ENUM")));
        assert!(checker.conversion_ty(callee("ENTITY")).is_none());
        assert!(checker
            .associated_conversion_ty(callee("NOT_DEFAULT"))
            .is_none());
        assert!(!checker.callee_is_declared(callee("ENTITY")));
        assert!(checker.conversion_ty(callee("GROUP")).is_none());
        assert!(!checker.callee_is_declared(callee("GROUP")));
        assert!(matches!(
            checker.conversion_ty(callee("ARRAY")),
            Some(Ty::Array { len: 2, .. })
        ));
        assert!(checker.conversion_ty(callee("TEXT")).is_some());
        assert_eq!(checker.conversion_ty(callee("NUMBER")), Some(Ty::Integer));
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    }
}

#[test]
fn enum_contract_queries_do_not_invent_members_of_a_derivation_cycle() {
    let mut sink = DiagnosticSink::default();
    let mut module =
        crate::syntax::parse_module(FileId(0), "module model; enum A(B); enum B(A);", &mut sink);
    let resolved = crate::resolve::resolve(std::slice::from_mut(&mut module), &mut sink);
    assert!(sink.has_errors(), "the source cycle remains diagnosed");
    let index = DeclarationIndex::collect(&resolved, std::slice::from_ref(&module));
    for item in &module.items {
        let Item::Enum(declaration) = item else {
            continue;
        };
        let id = resolved.declared(declaration.name.span).unwrap();
        assert!(index.enum_variants(id).is_none());
    }
}

#[test]
fn malformed_enum_bases_do_not_invent_members_or_hide_valid_neighbors() {
    let mut sources = [
        "module malformed;
         pub enum Scalar(integer);
         pub type ScalarAlias = Scalar;
         pub enum Derived(ScalarAlias);
         pub enum Array([healthy::State; 2]);",
        "module healthy;
         pub enum State { First = 3, Last = 9 }
         pub type Alias = State;
         pub enum Derived(Alias);",
    ];
    for _ in 0..2 {
        let (modules, resolved) = parse(&sources);
        let declarations = DeclarationIndex::collect(&resolved, &modules);
        let values = crate::types::enum_values::EnumValues::collect(&declarations);
        for (owner, declaration) in declarations.enumerations() {
            if resolved.def(owner).unwrap().module.as_deref() == Some("malformed") {
                assert!(
                    declarations.enum_variants(owner).is_none(),
                    "{}",
                    declaration.name.text
                );
                assert!(values.members(owner).is_none());
                assert!(values.width(owner).is_none());
            } else {
                let variants = declarations.enum_variants(owner).unwrap();
                assert_eq!(variants.len(), 2);
                assert_eq!(variants[0].1.name.text, "First");
                assert_eq!(variants[1].1.name.text, "Last");
                assert_eq!(values.width(owner), Some(1));
            }
        }
        sources.reverse();
    }
}

#[test]
fn generated_enum_members_keep_their_resolved_declaration_owner() {
    let mut sink = DiagnosticSink::default();
    let mut modules = vec![crate::syntax::parse_module(
        FileId(0),
        "module model;
        macro modes($Name: ident, $start: expr) { enum $Name { Low = $start, High } }
        modes!(Left, 9);
        modes!(Right, 3);
        enum Derived(Left);",
        &mut sink,
    )];
    crate::syntax::macros::expand(&mut modules, &HashMap::new(), &mut sink);
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    let declarations = DeclarationIndex::collect(&resolved, &modules);
    let enums: Vec<_> = modules[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Enum(enumeration) => Some(enumeration),
            _ => None,
        })
        .collect();
    assert_eq!(enums.len(), 3);
    // The two expansions' variants share the body's bytes, told apart only
    // by their expansion.
    let (left_low, right_low) = (
        enums[0].variants[0].name.span,
        enums[1].variants[0].name.span,
    );
    assert_eq!(
        (left_low.file, left_low.start, left_low.end),
        (right_low.file, right_low.start, right_low.end)
    );
    assert_ne!(left_low.expansion, right_low.expansion);
    for enumeration in &enums[..2] {
        let owner = resolved.declared(enumeration.name.span).unwrap();
        for ((id, source), expected) in declarations
            .enum_variants(owner)
            .unwrap()
            .iter()
            .zip(&enumeration.variants)
        {
            assert_eq!(resolved.def(*id).unwrap().parent, Some(owner));
            assert!(std::ptr::eq(*source, expected));
        }
    }
    let left = resolved.declared(enums[0].name.span).unwrap();
    let derived = resolved.declared(enums[2].name.span).unwrap();
    for (id, _) in declarations.enum_variants(derived).unwrap() {
        assert_eq!(resolved.def(id).unwrap().parent, Some(left));
    }
    let right = resolved.declared(enums[1].name.span).unwrap();
    let checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    for owner in [left, right, derived] {
        let names = checker
            .enum_member_names(owner)
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(names, ["Low", "High"]);
        for (name, (member, _)) in names
            .iter()
            .zip(checker.enum_values.members(owner).unwrap())
        {
            assert!(std::ptr::eq(
                *name,
                resolved.def(*member).unwrap().name.as_str()
            ));
        }
    }
    assert!(checker.conversion_exists(&Ty::named(derived), &Ty::named(left)));
    assert!(checker.conversion_exists(&Ty::named(left), &Ty::named(derived)));
    assert!(!checker.conversion_exists(&Ty::named(derived), &Ty::named(right)));
}

#[test]
fn checker_alias_types_share_applied_shapes_and_definition_site_identity() {
    let (modules, resolved) = parse(&[
        "module provider;
         const BASE: integer = 6;
         pub enum State { Idle, Ready }
         pub type Select<T> = T;
         pub type Window<T, N: integer> = [T; N..(N - 2)];
         pub type DefaultWindow = Window<State, BASE>;
         pub type Text = [Char];",
        "module caller;
         use provider::{Select, Window, DefaultWindow, Text};
         const BASE: integer = 99;
         enum State { Other }
         const scalar: Select<Select<real>> = 0;
         const down: Window<N = 6, T = integer> = 0;
         const nominal: DefaultWindow = 0;
         const text: [Text; 5] = 0;",
    ]);
    let mut sink = DiagnosticSink::default();
    let mut checker = Checker::new(
        &mut sink,
        &resolved,
        &modules,
        crate::types::Typed::default(),
    );
    checker.collect(&modules);
    let checked = |name| checker.ast_ty(&constant(&modules[1], name).ty);
    assert_eq!(checked("scalar"), Ty::Real);
    assert_eq!(
        checked("down"),
        Ty::Array {
            elem: Box::new(Ty::Integer),
            len: 3,
            family: None,
            low: 4,
        }
    );
    let Item::Enum(state) = &modules[0].items[1] else {
        panic!("provider State")
    };
    assert_eq!(
        checked("nominal"),
        Ty::Array {
            elem: Box::new(Ty::named(resolved.declared(state.name.span).unwrap())),
            len: 3,
            family: None,
            low: 4,
        }
    );
    assert_eq!(
        checker.declared_index_bounds(&constant(&modules[1], "down").ty),
        Some((6, 4))
    );
    assert_eq!(
        checker.declared_index_bounds(&constant(&modules[1], "nominal").ty),
        Some((6, 4)),
        "BASE belongs to the provider, not the caller"
    );
    assert_eq!(
        checked("text"),
        Ty::Array {
            elem: Box::new(Ty::Array {
                elem: Box::new(Ty::Char),
                len: 0,
                family: None,
                low: 0,
            }),
            len: 5,
            family: None,
            low: 0,
        }
    );
}

#[test]
fn checker_alias_cycles_use_shared_normalization_without_follow_on_types() {
    for source in [
        "module m; type A = B; type B = A; const value: A = 0;",
        "module m; type A<T> = (T, A<(T, T)>); const value: A<integer> = 0;",
    ] {
        let mut sink = DiagnosticSink::default();
        let mut modules = [crate::syntax::parse_module(FileId(0), source, &mut sink)];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(sink.has_errors(), "the resolver diagnoses the cycle");
        let checker = Checker::new(
            &mut sink,
            &resolved,
            &modules,
            crate::types::Typed::default(),
        );
        assert_eq!(
            checker.ast_ty(&constant(&modules[0], "value").ty),
            Ty::Error
        );
    }
}

#[test]
fn generic_aliases_substitute_resolved_type_and_value_parameters() {
    let (modules, resolved) = parse(&[
        "module provider; const BASE: integer = 6; const N: integer = 40;
         pub entity Device<T, N: integer> {}
         pub type Pipe<T, N: integer> = Device<T, (N + BASE)>;
         pub type Route<T, Count: integer> = Pipe<T, Count>;
         pub type Group<T, Count: integer> = [Route<T, Count>; 2];
         pub type Select<T> = T;",
        "module caller; use provider::{Route, Group, Select, Pipe}; const BASE: integer = 99;
         const a: Route<real, 3> = 0; const b: Route<Count = 4, T = integer> = 0;
         const group: Group<integer, 4> = 0; const forwarded: Select<Pipe<integer, 5>> = 0;",
    ]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    for (name, expected) in [("a", 9), ("b", 10), ("forwarded", 11)] {
        let ty = &constant(&modules[1], name).ty;
        assert!(index.entity_type_id(ty).is_some(), "{name}");
        let normalized = index.normalize_type(ty).unwrap();
        let Type::Generic { args, .. } = normalized.as_ref() else {
            panic!("{name}: {normalized:?}")
        };
        let GenericArg::Positional(value) = &args[1] else {
            panic!("{args:?}")
        };
        assert_eq!(evaluate(value, &index, 0), Ok(expected));
        assert!(matches!(args[0], GenericArg::PositionalType(_)));
    }
    let group = index
        .normalize_type(&constant(&modules[1], "group").ty)
        .unwrap();
    assert!(
        matches!(group.as_ref(), Type::Indexed { base, .. } if matches!(base.as_ref(), Type::Generic { .. }))
    );
}

#[test]
fn nested_applications_are_not_alias_definition_cycles() {
    let (modules, resolved) = parse(&["module m; type Select<T> = T;
        const x: Select<Select<integer>> = 0;"]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    let normalized = index
        .normalize_type(&constant(&modules[0], "x").ty)
        .unwrap();
    assert!(matches!(normalized.as_ref(), Type::Path(path) if path.segments[0].text == "integer"));
}

#[test]
fn prepared_trait_arguments_borrow_values_and_reuse_resolved_bindings() {
    let (modules, resolved) = parse(&["module model;
        trait Contract<T, N: integer> { fn inspect(value: [T; N]) -> [T; N]; }
        struct Value {} impl Contract<N = 3, T = real> for Value {
            fn inspect(value: [real; 3]) -> [real; 3] { return value; }
        }"]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    let Item::Trait(contract) = &modules[0].items[0] else {
        panic!("trait")
    };
    let Item::Impl(implementation) = &modules[0].items[2] else {
        panic!("impl")
    };
    let arguments = index
        .arguments(&contract.params, &implementation.trait_args)
        .unwrap();
    let parameter = resolved
        .declared(contract.params.params[1].name.span)
        .unwrap();
    let GenericArg::Named { value, .. } = &implementation.trait_args[0] else {
        panic!("value")
    };
    assert!(std::ptr::eq(arguments.value(parameter).unwrap(), value));
    assert!(arguments
        .value(
            resolved
                .declared(contract.params.params[0].name.span)
                .unwrap()
        )
        .is_none());
    let method = &contract.items[0];
    for ty in [
        method.params[1].ty.as_ref().unwrap(),
        method.ret.as_ref().unwrap(),
    ] {
        let instantiated = index.instantiate_type(&arguments, ty).unwrap();
        let Type::Indexed {
            base,
            index: Some(width),
            ..
        } = instantiated.as_ref()
        else {
            panic!("array")
        };
        assert!(matches!(base.as_ref(), Type::Path(path) if path.segments[0].text == "real"));
        assert_eq!(evaluate(width, &index, 0), Ok(3));
    }
}

#[test]
fn layout_contracts_borrow_struct_bases_fields_ports_and_alias_targets() {
    let (modules, resolved) = parse(&["module model;
        enum Wire { Low, High }
        struct Packet<N: integer> { data: [integer; N] }
        #[vector] struct Derived<N: integer>([Wire; N]);
        entity Bus<N: integer> { data: [integer; N] in }
        type Alias<N: integer> = Packet<N>;"]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    for item in &modules[0].items {
        let (name, parameters, expected): (_, _, Vec<&Type>) = match item {
            Item::Struct(declaration) => (
                &declaration.name,
                &declaration.params,
                declaration
                    .base
                    .iter()
                    .chain(declaration.fields.iter().map(|field| &field.ty))
                    .collect(),
            ),
            Item::Entity(declaration) => (
                &declaration.name,
                &declaration.params,
                declaration.ports.iter().map(|port| &port.ty).collect(),
            ),
            Item::Using(Using {
                kind: UsingKind::Alias { name, params, ty },
                ..
            }) => (name, params, vec![ty]),
            _ => continue,
        };
        let id = resolved.declared(name.span).unwrap();
        assert!(std::ptr::eq(index.layout_params(id).unwrap(), parameters));
        let actual: Vec<_> = index.layout_types(id).collect();
        assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!(std::ptr::eq(actual, expected));
        }
    }
}

#[test]
fn generic_aliases_accept_impl_self_but_not_value_locals() {
    let (modules, resolved) = parse(&["module model;
        type Identity<T> = T; struct Value {}
        impl Value {
            fn inspect(value: integer) -> Value {
                let owner: Identity<Self> = self;
                let invalid: Identity<value> = self;
                return self;
            }
        }"]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    let Item::Impl(implementation) = &modules[0].items[2] else {
        panic!("impl")
    };
    let ImplItem::Fn(function) = &implementation.items[0] else {
        panic!("function")
    };
    for (position, statement) in function.body.as_ref().unwrap().stmts[..2]
        .iter()
        .enumerate()
    {
        let Stmt::Let(declaration) = statement else {
            panic!("let")
        };
        assert_eq!(
            index
                .normalize_type(declaration.ty.as_ref().unwrap())
                .is_some(),
            position == 0
        );
    }
}

#[test]
fn generic_aliases_share_integer_contract_classification() {
    let (modules, resolved) = parse(&["module m; type Select<T> = T;
        fn plus(n: Select<integer>) -> Select<integer> { return n + 1; }
        const RESULT: Select<integer> = plus(6);
        const AGAIN: integer = RESULT + 1;"]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    assert_eq!(
        evaluate(&constant(&modules[0], "RESULT").value, &index, 0),
        Ok(7)
    );
    assert_eq!(
        evaluate(&constant(&modules[0], "AGAIN").value, &index, 0),
        Ok(8)
    );
}

#[test]
fn aliases_inside_tuples_and_view_targets_normalize_recursively() {
    let (modules, resolved) = parse(&["module m;
        struct Box<T> { pub value: T }
        struct Bus<T> { pub data: T }
        view Source<T> for Bus<T> { data out }
        type Holder<T> = Box<T>; type Transport<T> = Bus<T>;
        type Pair<T> = (Holder<T>, Transport<T> Source);
        const C: Pair<integer> = 0;"]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    let normalized = index
        .normalize_type(&constant(&modules[0], "C").ty)
        .unwrap();
    let Type::Tuple { elems, .. } = normalized.as_ref() else {
        panic!("{normalized:?}")
    };
    for (ty, expected) in [(&elems[0], "Box"), (&elems[1], "Bus")] {
        let target = match ty {
            Type::View { target, .. } => target.as_ref(),
            other => other,
        };
        let Type::Generic { base, args, .. } = target else {
            panic!("{target:?}")
        };
        let Type::Path(path) = base.as_ref() else {
            panic!("{base:?}")
        };
        assert_eq!(
            resolved
                .def(resolved.resolved(path.span).unwrap())
                .unwrap()
                .name,
            expected
        );
        assert!(
            matches!(&args[0], GenericArg::PositionalType(Type::Path(p)) if p.segments[0].text == "integer")
        );
    }
}

#[test]
fn entity_alias_normalization_retains_shape_and_borrows_unchanged_types() {
    let (modules, resolved) = parse(&[
        "module provider; const BASE: integer = 6;
         pub entity Cell<W: integer> {}
         pub type Fixed = Cell<(BASE + 1)>; pub type Link = Fixed; pub type Group = [Link; 2];",
        "module caller; use provider::{Cell, Link, Group}; const BASE: integer = 99;
         const direct: Cell<7> = 0; const linked: Link = 0;
         const grouped: Group = 0; const wrapped: [Link; 3] = 0;",
    ]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    let direct = &constant(&modules[1], "direct").ty;
    let normalized = index.normalize_type(direct).unwrap();
    assert!(matches!(normalized, std::borrow::Cow::Borrowed(_)));
    assert!(std::ptr::eq(normalized.as_ref(), direct));
    let target = modules[0]
        .items
        .iter()
        .find_map(|item| match item {
            Item::Using(Using {
                kind: UsingKind::Alias { name, ty, .. },
                ..
            }) if name.text == "Fixed" => Some(ty),
            _ => None,
        })
        .unwrap();
    let linked = index
        .normalize_type(&constant(&modules[1], "linked").ty)
        .unwrap();
    assert!(matches!(linked, std::borrow::Cow::Borrowed(_)));
    assert!(std::ptr::eq(linked.as_ref(), target));
    let Type::Generic { args, .. } = linked.as_ref() else {
        unreachable!()
    };
    let GenericArg::Positional(value) = &args[0] else {
        unreachable!()
    };
    assert_eq!(evaluate(value, &index, 0), Ok(7));
    for name in ["linked", "grouped", "wrapped"] {
        assert_eq!(
            index.entity_type_id(&constant(&modules[1], name).ty),
            index.entity_type_id(direct)
        );
    }
    let wrapped = index
        .normalize_type(&constant(&modules[1], "wrapped").ty)
        .unwrap();
    assert!(matches!(wrapped, std::borrow::Cow::Owned(_)));
    let Type::Indexed {
        base,
        index: Some(size),
        ..
    } = wrapped.as_ref()
    else {
        unreachable!()
    };
    assert!(matches!(base.as_ref(), Type::Generic { .. }));
    assert_eq!(evaluate(size, &index, 0), Ok(3));
}

#[test]
fn same_leaf_entity_aliases_select_their_own_definitions_and_values() {
    let (modules, resolved) = parse(&[
        "module left; pub entity Cell<W: integer> {} pub type Link = Cell<7>;",
        "module right; pub entity Cell<W: integer> {} pub type Link = Cell<11>;",
        "module caller; use L = left::Link; use R = right::Link;
         const l: L = 0; const r: R = 0;",
    ]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    let l = &constant(&modules[2], "l").ty;
    let r = &constant(&modules[2], "r").ty;
    assert_ne!(index.entity_type_id(l), index.entity_type_id(r));
    for (ty, expected) in [(l, 7), (r, 11)] {
        let normalized = index.normalize_type(ty).unwrap();
        let Type::Generic { args, .. } = normalized.as_ref() else {
            unreachable!()
        };
        let GenericArg::Positional(value) = &args[0] else {
            unreachable!()
        };
        assert_eq!(evaluate(value, &index, 0), Ok(expected));
        let Type::Path(path) = ty else { unreachable!() };
        assert_eq!(
            resolved.entity_id(resolved.resolved(path.span).unwrap()),
            index.entity_type_id(ty)
        );
    }
}

#[test]
fn cyclic_or_unresolved_aliases_do_not_invent_an_entity() {
    for source in [
        "module m; type A = B; type B = A; const c: A = 0;",
        "module m; type A = Missing; const c: A = 0;",
    ] {
        let mut sink = DiagnosticSink::default();
        let module = crate::syntax::parse_module(FileId(0), source, &mut sink);
        let mut modules = [module];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(sink.has_errors());
        let index = DeclarationIndex::collect(&resolved, &modules);
        let ty = &constant(&modules[0], "c").ty;
        assert!(index.normalize_type(ty).is_none());
        assert!(index.entity_type_id(ty).is_none());
    }
}

#[test]
fn entity_declarations_are_borrowed_and_import_renames_keep_identity() {
    let left = "module left; pub entity Cell { value: integer out }";
    let right = "module right; pub entity Cell { value: real out }";
    let caller = "module caller; use L = left::Cell; use R = right::Cell;
        entity Top {} impl Top { let l: L; let r: R; }";
    for sources in [[left, right, caller], [caller, right, left]] {
        let (modules, resolved) = parse(&sources);
        let index = DeclarationIndex::collect(&resolved, &modules);
        let declaration = |module_name: &str| {
            modules
                .iter()
                .find(|module| module.path.segments[0].text == module_name)
                .and_then(|module| {
                    module.items.iter().find_map(|item| match item {
                        Item::Entity(entity) => Some(entity),
                        _ => None,
                    })
                })
                .unwrap()
        };
        let left = declaration("left");
        let right = declaration("right");
        let left_id = resolved.declared(left.name.span).unwrap();
        let right_id = resolved.declared(right.name.span).unwrap();
        assert_ne!(left_id, right_id);
        assert!(std::ptr::eq(index.entity(left_id).unwrap(), left));
        assert!(std::ptr::eq(index.entity(right_id).unwrap(), right));
        assert!(index.function(left_id).is_none());
        assert!(index.constant(right_id).is_none());
        let module = modules
            .iter()
            .find(|m| m.path.segments[0].text == "caller")
            .unwrap();
        let implementation = module
            .items
            .iter()
            .find_map(|item| match item {
                Item::Impl(implementation) => Some(implementation),
                _ => None,
            })
            .unwrap();
        for (item, expected) in implementation.items.iter().zip([left_id, right_id]) {
            let crate::syntax::ast::ImplItem::Let(declaration) = item else {
                unreachable!()
            };
            assert_eq!(
                index.entity_type_id(declaration.ty.as_ref().unwrap()),
                Some(expected)
            );
        }
    }
}

#[test]
fn entity_classification_uses_resolved_wrappers_not_shadowed_or_missing_names() {
    let (modules, resolved) = parse(&["module m; entity Cell {}
        entity Buffer<T> {} impl<T> Buffer<T> { let data: T; }
        entity Top {} impl Top { let cells: [Cell; 2]; let buffer: Buffer<integer>; }"]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    for item in &modules[0].items {
        let Item::Impl(implementation) = item else {
            continue;
        };
        for item in &implementation.items {
            let crate::syntax::ast::ImplItem::Let(declaration) = item else {
                continue;
            };
            assert_eq!(
                index
                    .entity_type_id(declaration.ty.as_ref().unwrap())
                    .is_some(),
                declaration.name.text != "data"
            );
        }
    }
    let mut sink = DiagnosticSink::default();
    let missing =
        crate::syntax::parse_module(FileId(99), "module missing; const c: Cell = 1;", &mut sink);
    assert!(index.entity_type_id(&constant(&missing, "c").ty).is_none());
}

#[test]
fn trait_contracts_borrow_source_identity_and_rebuild_after_rewrites() {
    let left = "module left; pub trait Contract {
        fn required() -> integer;
        fn fallback() -> integer { return 3; }
    }";
    let right = "module right; pub trait Contract {
        fn other() -> real;
        fn fallback() -> real { return 2.5; }
    }";
    let caller = "module caller; use L = left::Contract; use R = right::Contract;
        struct Value(integer);
        impl L for Value { fn required() -> integer { return 1; } }
        impl R for Value { fn other() -> real { return 2.5; } }";
    for sources in [[left, right, caller], [caller, right, left]] {
        let (mut modules, resolved) = parse(&sources);
        {
            let index = DeclarationIndex::collect(&resolved, &modules);
            let mut ids = Vec::new();
            for module in &modules {
                for item in &module.items {
                    match item {
                        Item::Trait(contract) => {
                            let id = resolved.declared(contract.name.span).unwrap();
                            let borrowed = index.trait_decl(id).unwrap();
                            assert!(std::ptr::eq(borrowed, contract));
                            assert!(std::ptr::eq(&borrowed.items, &contract.items));
                            assert!(index.function(id).is_none());
                            ids.push(id);
                        }
                        Item::Impl(implementation) => {
                            let path = implementation.trait_.as_ref().unwrap();
                            let id = resolved.resolved(path.span).unwrap();
                            let contract = index.trait_decl(id).unwrap();
                            assert_eq!(
                                contract.items[0].name.text,
                                if path.segments[0].text == "L" {
                                    "required"
                                } else {
                                    "other"
                                }
                            );
                        }
                        Item::Struct(declaration) => assert!(index
                            .trait_decl(resolved.declared(declaration.name.span).unwrap())
                            .is_none()),
                        _ => {}
                    }
                }
            }
            assert_eq!(ids.len(), 2);
            assert_ne!(ids[0], ids[1]);
        }
        let mut changed = Vec::new();
        for module in &mut modules {
            for item in &mut module.items {
                if let Item::Trait(contract) = item {
                    changed.push(resolved.declared(contract.name.span).unwrap());
                    contract.items[0].name.text = "rewritten".into();
                }
            }
        }
        let index = DeclarationIndex::collect(&resolved, &modules);
        for id in changed {
            assert_eq!(
                index.trait_decl(id).unwrap().items[0].name.text,
                "rewritten"
            );
        }
    }
}

#[test]
fn declarations_and_contracts_borrow_the_original_ast() {
    let (modules, resolved) = parse(&["module a;
        const VALUE: integer = 40 + 2;
        fn function(n: integer) -> integer { return n + VALUE; }"]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    let value = constant(&modules[0], "VALUE");
    let id = resolved.declared(value.name.span).unwrap();
    assert!(std::ptr::eq(index.constant(id).unwrap(), value));
    assert!(index.function(id).is_none());
    let Item::Fn(function) = &modules[0].items[1] else {
        unreachable!()
    };
    let id = resolved.declared(function.name.span).unwrap();
    let borrowed = index.function(id).unwrap();
    assert!(std::ptr::eq(borrowed, function));
    assert!(std::ptr::eq(&borrowed.params, &function.params));
    assert!(std::ptr::eq(&borrowed.ret, &function.ret));
    assert!(index.constant(id).is_none());
}

#[test]
fn equal_names_imports_and_constant_aliases_keep_resolved_identity() {
    let (modules, resolved) = parse(&[
        "module left; pub const VALUE: integer = 4;
         pub fn calculate(n: integer) -> integer { return n + VALUE; }",
        "module right; pub const VALUE: integer = 12;
         pub fn calculate(n: integer) -> integer { return n + VALUE; }",
        "module caller; use left_call = left::calculate; use right_call = right::calculate;
         use L = left::VALUE; use R = right::VALUE;
         const LEFT: integer = L; const RIGHT: integer = R;
         const SUM: integer = left_call(LEFT) + right_call(RIGHT);
         const QUALIFIED: integer = left::calculate(1) + right::calculate(2);",
        "module imported; use left::calculate;
         const RESULT: integer = calculate(3);",
    ]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    assert_eq!(
        evaluate(&constant(&modules[2], "SUM").value, &index, 0),
        Ok(32)
    );
    assert_eq!(
        evaluate(&constant(&modules[2], "QUALIFIED").value, &index, 0),
        Ok(19)
    );
    assert_eq!(
        evaluate(&constant(&modules[3], "RESULT").value, &index, 0),
        Ok(7)
    );
}

#[test]
fn module_constants_are_not_captured_by_caller_parameters() {
    let (modules, resolved) = parse(&["module a;
        const VALUE: integer = 7;
        fn global_value() -> integer { return VALUE; }
        fn caller(VALUE: integer) -> integer { return global_value() + VALUE; }
        const RESULT: integer = caller(90);"]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    assert_eq!(
        evaluate(&constant(&modules[0], "RESULT").value, &index, 0),
        Ok(97)
    );
}

#[test]
fn an_unresolved_spelling_never_falls_back_to_a_known_leaf() {
    let (modules, resolved) = parse(&["module a; const VALUE: integer = 7;
        fn calculate(n: integer) -> integer { return n; }"]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    let mut sink = DiagnosticSink::default();
    let other = crate::syntax::parse_module(
        FileId(99),
        "module other; const MISSING: integer = VALUE; const CALL: integer = calculate(1);",
        &mut sink,
    );
    let Expr::Path(path) = &constant(&other, "MISSING").value else {
        unreachable!()
    };
    assert!(index.constant_path(path).is_none());
    let Expr::Call { callee, .. } = &constant(&other, "CALL").value else {
        unreachable!()
    };
    let Expr::Path(path) = callee.as_ref() else {
        unreachable!()
    };
    assert!(index.function_path(path).is_none());
}

#[test]
fn generic_function_contracts_borrow_source_and_preserve_foreign_provenance() {
    let mut sources = [
        "module left;
         pub fn choose<T>(value: T) -> T { return value; }
         pub fn forward<T>(value: T) -> T;",
        "module right; extern \"C\" { pub fn choose<T>(value: T) -> T; }",
    ];
    for _ in 0..2 {
        let (modules, resolved) = parse(&sources);
        let mut index = DeclarationIndex::collect(&resolved, &modules);
        let mut bare = DeclarationIndex::new(&resolved);
        let mut checked = 0;
        for item in modules.iter().flat_map(|module| &module.items) {
            let (functions, module) = match item {
                Item::Fn(function) => (std::slice::from_ref(function), true),
                Item::ExternBlock { fns, .. } => (fns.as_slice(), false),
                _ => continue,
            };
            for function in functions {
                let id = resolved.declared(function.name.span).unwrap();
                bare.insert_function(function);
                assert!(std::ptr::eq(bare.function(id).unwrap(), function));
                assert!(
                    bare.module_function(id).is_none(),
                    "a bare insertion has no container evidence"
                );
                assert!(std::ptr::eq(index.function(id).unwrap(), function));
                assert_eq!(index.module_function(id).is_some(), module);
                if let Some(borrowed) = index.module_function(id) {
                    assert!(std::ptr::eq(borrowed, function));
                    assert!(std::ptr::eq(&borrowed.generics, &function.generics));
                    assert!(std::ptr::eq(&borrowed.params[0], &function.params[0]));
                }
                index.insert_function(function);
                assert_eq!(
                    index.module_function(id).is_some(),
                    module,
                    "re-insertion must retain foreign source provenance"
                );
                checked += 1;
            }
        }
        assert_eq!(checked, 3);
        sources.reverse();
    }
}

#[test]
fn foreign_prototypes_are_indexed_but_never_executed_as_constants() {
    let (modules, resolved) = parse(&["module a;
        extern \"C\" { fn host(n: integer) -> integer; }
        const CALL: integer = host(1);"]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    let Expr::Call { callee, .. } = &constant(&modules[0], "CALL").value else {
        unreachable!()
    };
    let Expr::Path(path) = callee.as_ref() else {
        unreachable!()
    };
    assert!(index.function_path(path).unwrap().body.is_none());
    assert_eq!(
        evaluate(&constant(&modules[0], "CALL").value, &index, 0)
            .unwrap_err()
            .reason,
        Reason::Unsupported
    );
}

#[test]
fn integer_analysis_follows_aliases_but_does_not_erase_other_value_types() {
    let (modules, resolved) = parse(&["module a;
        type Count = integer; type Alias = Count;
        fn calculate(n: Alias) -> Count { return n + 1; }
        fn array() -> [integer; 2] { return [1, 2]; }
        fn real_argument(n: real) -> integer { return 1; }
        fn real_value() -> real { return 2.5; }
        fn count_value() -> natural { return 3; }
        const RESULT: integer = calculate(6);
        const ARRAY: [integer; 2] = array();
        const REAL: integer = real_argument(1);
        const FRACTION: real = real_value();
        const COUNT: natural = count_value();"]);
    let index = DeclarationIndex::collect(&resolved, &modules);
    assert_eq!(
        evaluate(&constant(&modules[0], "RESULT").value, &index, 0),
        Ok(7)
    );
    assert_eq!(
        evaluate(&constant(&modules[0], "REAL").value, &index, 0),
        Ok(1)
    );
    for name in ["ARRAY", "REAL", "FRACTION", "COUNT"] {
        let Expr::Call { callee, .. } = &constant(&modules[0], name).value else {
            unreachable!()
        };
        let Expr::Path(path) = callee.as_ref() else {
            unreachable!()
        };
        assert!(
            index.function_path(path).is_some(),
            "the declaration still exists"
        );
        assert!(
            crate::types::consteval::Environment::function(&index, callee).is_some(),
            "the shared typed interpreter supports this declaration"
        );
    }
    let Value::Array {
        element,
        values,
        left,
        descending,
    } = evaluate_value(&constant(&modules[0], "ARRAY").value, &index, None, 0).unwrap()
    else {
        panic!("array value");
    };
    assert_eq!(element.as_ref(), &Ty::Integer);
    assert_eq!(values.as_ref(), &[Value::Integer(1), Value::Integer(2)]);
    assert_eq!((left, descending), (0, false));
    for (name, expected) in [("FRACTION", Value::Real(2.5)), ("COUNT", Value::Natural(3))] {
        let value = evaluate_value(&constant(&modules[0], name).value, &index, None, 0).unwrap();
        assert_eq!(value, expected, "{name}");
        assert_eq!(
            Source::new(&index).word(value),
            None,
            "{name}: no untyped ABI word"
        );
    }
    for name in ["ARRAY", "FRACTION", "COUNT"] {
        assert_eq!(
            evaluate(&constant(&modules[0], name).value, &index, 0)
                .unwrap_err()
                .reason,
            Reason::Unsupported,
            "{name}: an integer query must not erase the value type"
        );
    }
}

#[test]
fn indexes_rebuilt_after_rewrites_see_the_current_body() {
    let (mut modules, resolved) = parse(&["module a;
        fn value() -> integer { return 1; }
        const RESULT: integer = value();"]);
    {
        let index = DeclarationIndex::collect(&resolved, &modules);
        assert_eq!(
            evaluate(&constant(&modules[0], "RESULT").value, &index, 0),
            Ok(1)
        );
    }
    let Item::Fn(function) = &mut modules[0].items[0] else {
        unreachable!()
    };
    let crate::syntax::ast::Stmt::Return {
        value: Some(Expr::Int { text, .. }),
        ..
    } = &mut function.body.as_mut().unwrap().stmts[0]
    else {
        unreachable!()
    };
    *text = "9".into();
    let index = DeclarationIndex::collect(&resolved, &modules);
    assert_eq!(
        evaluate(&constant(&modules[0], "RESULT").value, &index, 0),
        Ok(9)
    );
}

#[test]
fn recursive_aliases_inside_tuples_and_transformed_arguments_are_diagnosed() {
    for source in [
        "module m; type Tree<T> = (T, Tree<(T, T)>);",
        "module m; type A<T> = (T, B<T>); type B<U> = (U, A<U>);",
    ] {
        let mut sink = DiagnosticSink::default();
        let module = crate::syntax::parse_module(FileId(0), source, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let mut modules = [module];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        assert!(
            sink.diagnostics()
                .iter()
                .any(|d| d.code == Some(crate::diag::codes::DUPLICATE_ITEM)
                    && d.message.contains("is defined in terms of itself")),
            "{:?}",
            sink.diagnostics()
        );
        let index = DeclarationIndex::collect(&resolved, &modules);
        assert!(modules[0].items.iter().any(|item| matches!(item, Item::Using(Using { kind: UsingKind::Alias { ty, .. }, .. }) if index.alias_cycle(ty).is_some())));
    }
}

#[test]
fn resolved_alias_materialization_visits_trait_contract_arguments() {
    let (mut modules, resolved) = parse(&["module m;
        trait Apply<Input, Output> { fn apply(value: Input) -> Output; }
        struct Counter(integer);
        type Scalar<T: Apply<integer, integer>> = T;
        impl Apply<Scalar<integer>, Scalar<integer>> for Counter {
            fn apply(value: Scalar<integer>) -> Scalar<integer> { return value; }
        }"]);
    let mut sink = DiagnosticSink::default();
    crate::resolve::normalize_aliases(&mut modules, &resolved, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    let implementation = modules[0]
        .items
        .iter()
        .find_map(|item| match item {
            Item::Impl(implementation) => Some(implementation),
            _ => None,
        })
        .unwrap();
    assert_eq!(implementation.trait_args.len(), 2);
    for argument in &implementation.trait_args {
        let ty = argument.as_type().unwrap();
        assert!(
            matches!(ty, Type::Path(path) if path.segments[0].text == "integer"),
            "{argument:?}"
        );
    }
}
