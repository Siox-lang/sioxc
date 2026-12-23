//! Enum consumers borrow the shared phase facts, including incomplete ones.

use super::*;
use crate::diag::codes;

#[test]
fn logic_classification_does_not_inherit_encoding_from_a_namesake() {
    let mut sink = DiagnosticSink::new();
    let mut modules = [
        "module encoded; pub enum Mark { A, B } fn read(value: Mark) -> Mark { return value; }",
        "module plain; pub enum Mark { A, B, C } fn read(value: Mark) -> Mark { return value; }",
    ]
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
    for (module, encoded) in modules.iter().zip([true, false]) {
        let ast::Item::Enum(enumeration) = &module.items[0] else {
            panic!("enum")
        };
        let owner = resolved.declared(enumeration.name.span).unwrap();
        let ast::Item::Fn(function) = &module.items[1] else {
            panic!("function")
        };
        let ast::Stmt::Return {
            value: Some(expression),
            ..
        } = &function.body.as_ref().unwrap().stmts[0]
        else {
            panic!("return")
        };
        if encoded {
            let key = lowering.free_fns.enum_id_key(owner).unwrap();
            lowering
                .out
                .logic_encodings
                .insert(key, LogicEncoding::default());
            lowering.encoded_enum_owners.insert(owner);
        }
        lowering
            .expr_types
            .insert(ast::expr_span(expression), crate::types::Ty::named(owner));
        assert_eq!(lowering.is_logic_scalar(expression), encoded);
    }
}

fn fixtures(
    reversed: bool,
) -> (
    Vec<Module>,
    Resolved,
    std::sync::Arc<crate::types::enum_values::EnumValues>,
) {
    let mut sink = DiagnosticSink::new();
    let mut modules = vec![
        crate::syntax::parse_module(
            crate::diag::FileId(0),
            "module left;
             pub enum Code { First = 19, Last = 7, 'a' = 5 }
             pub enum Derived(Code);
             pub type Alias = Code;
             const LEFT: Alias = Alias::Last;
             extern \"C\" { fn unknown() -> integer; }
             enum Partial { Known = 13, Unknown = unknown(), Following, Last = 4 }
             enum Wide { Huge = 18446744073709551616 }
             enum Empty {}
             enum LoopA(LoopB); enum LoopB(LoopA);",
            &mut sink,
        ),
        crate::syntax::parse_module(
            crate::diag::FileId(1),
            "module right;
             pub enum Code { First = 31, Last = 11, 'a' = 3 }
             const RIGHT: Code = Code::Last;",
            &mut sink,
        ),
    ];
    if reversed {
        modules.reverse();
    }
    let resolved = crate::resolve::resolve(&mut modules, &mut sink);
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::diag::Severity::Error)
        .collect();
    assert_eq!(errors.len(), 2, "{:?}", sink.diagnostics());
    for name in ["LoopA", "LoopB"] {
        assert!(
            errors.iter().any(|diagnostic| {
                diagnostic.code == Some(codes::DUPLICATE_ITEM)
                    && diagnostic.message
                        == format!("enum `left::{name}` is defined in terms of itself")
            }),
            "missing intentional cycle diagnostic for {name}: {errors:?}"
        );
    }
    let declarations = crate::resolve::declarations::DeclarationIndex::collect(&resolved, &modules);
    let values = std::sync::Arc::new(crate::types::enum_values::EnumValues::collect(
        &declarations,
    ));
    (modules, resolved, values)
}

#[test]
fn enum_member_queries_borrow_original_facts_without_name_or_order_capture() {
    for reversed in [false, true] {
        let (modules, resolved, values) = fixtures(reversed);
        let mut sink = DiagnosticSink::new();
        let mut lowering = Lowering::new(&mut sink, &resolved);
        lowering
            .free_fns
            .set_enum_values(std::sync::Arc::clone(&values));
        let _constants = lowering.collect(&modules);
        for (key, expected) in [("left::Code", 19), ("right::Code", 31)] {
            let owner = lowering.free_fns.enum_key_id(key).unwrap();
            assert!(std::ptr::eq(
                values.members(owner).unwrap(),
                lowering.free_fns.enum_members(owner).unwrap()
            ));
            assert_eq!(lowering.enum_variant(key, "First"), Some(expected));
            assert_eq!(
                lowering.enum_members(key).unwrap().next(),
                Some(("First", expected))
            );
        }
        assert_eq!(lowering.char_disc('a', "left::Code"), Some(5));
        assert_eq!(lowering.char_disc('a', "right::Code"), Some(3));
        assert_eq!(lowering.enum_variant("Derived", "Last"), Some(7));
        assert!(lowering.enum_members("Code").is_none());
        assert!(lowering.enum_members("absent::Code").is_none());
        assert!(lowering.enum_variant("left::Code", "Missing").is_none());
        assert!(lowering.enum_variant("Alias", "Last").is_none());
        for declaration in modules.iter().flat_map(|module| &module.items) {
            let ast::Item::Const(declaration) = declaration else {
                continue;
            };
            let ast::Expr::Path(path) = &declaration.value else {
                panic!("expected a variant path")
            };
            let expected = if declaration.name.text == "LEFT" {
                7
            } else {
                11
            };
            assert_eq!(lowering.enum_variant_path(path), Some(expected));
        }
        let constants = constant_values::EnumConstants::new(&lowering);
        assert_eq!(
            constants.owner("left::Code"),
            lowering.free_fns.enum_key_id("left::Code")
        );
        assert_eq!(
            constants.owner("right::Code"),
            lowering.free_fns.enum_key_id("right::Code")
        );
        assert!(constants.owner("Code").is_none());
        assert_eq!(std::sync::Arc::strong_count(&values), 2);
    }
}

#[test]
fn enum_member_recovery_keeps_unknown_wide_empty_and_cyclic_facts_distinct() {
    for reversed in [false, true] {
        let (modules, resolved, values) = fixtures(reversed);
        let mut sink = DiagnosticSink::new();
        let mut lowering = Lowering::new(&mut sink, &resolved);
        let _constants = lowering.collect(&modules);
        let owner = lowering.free_fns.enum_key_id("Partial").unwrap();
        assert!(lowering.free_fns.enum_members(owner).is_none());
        assert!(lowering.enum_variant("Partial", "Known").is_none());
        lowering
            .free_fns
            .set_enum_values(std::sync::Arc::clone(&values));
        assert_eq!(
            lowering
                .enum_members("Partial")
                .unwrap()
                .collect::<Vec<_>>(),
            vec![("Known", 13), ("Last", 4)]
        );
        assert!(lowering.enum_variant("Partial", "Unknown").is_none());
        assert!(lowering.enum_variant("Partial", "Following").is_none());
        let wide = lowering.free_fns.enum_key_id("Wide").unwrap();
        assert_eq!(
            lowering.free_fns.enum_members(wide).unwrap()[0].1,
            Some(1i128 << 64)
        );
        assert_eq!(lowering.enum_members("Wide").unwrap().count(), 0);
        assert_eq!(lowering.enum_members("Empty").unwrap().count(), 0);
        assert!(lowering.enum_members("LoopA").is_none());
        assert!(lowering.enum_members("LoopB").is_none());
        assert_eq!(lowering.enum_variant("left::Code", "First"), Some(19));
        assert_eq!(lowering.enum_variant("right::Code", "First"), Some(31));
    }
}
