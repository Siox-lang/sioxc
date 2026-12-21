//! Persistent declaration keys must not encode file/definition allocation order.

use siox::compiler::{CompileRequest, Compiler, Emit, FailureKind, ModuleSource, SourceInput};
use siox::diag::{DiagnosticSink, SourceMap};
use siox::resolve::{
    self, CrateIdentity, DefId, DefKind, DefinitionNamespace, DefinitionPath, PersistentReference,
    Resolved,
};
use siox::syntax::{ast::Module, lexer::Lexer, parser::Parser};
use siox::types::{PersistentTy, Ty, TypeIdentityError, TypeImportContext, TypeImportError, Typed};

fn resolved(sources: &[(&str, &str)], identity: &CrateIdentity) -> (Resolved, Vec<Module>) {
    let mut files = SourceMap::new();
    let mut sink = DiagnosticSink::new();
    let mut modules = Vec::new();
    for (path, text) in sources {
        let file = files.add(*path, *text);
        let tokens = Lexer::new(file, text).tokenize(&mut sink);
        modules.push(Parser::new(text, tokens, &mut sink).parse_module());
    }
    let resolved = resolve::resolve_with_crate(&mut modules, &mut sink, identity);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    (resolved, modules)
}

fn item(resolved: &Resolved, module: &str, name: &str, kind: DefKind) -> DefId {
    DefId(
        resolved
            .defs()
            .iter()
            .position(|definition| {
                definition.module.as_deref() == Some(module)
                    && definition.name == name
                    && definition.kind == kind
            })
            .unwrap() as u32,
    )
}

fn checked(sources: &[(&str, &str)], identity: &CrateIdentity) -> (Resolved, Typed) {
    let (resolved, modules) = resolved(sources, identity);
    let mut sink = DiagnosticSink::new();
    let typed = siox::types::check(&modules, &resolved, &mut sink);
    assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
    (resolved, typed)
}

fn family_type(typed: &Typed, resolved: &Resolved, key: &str) -> Ty {
    typed
        .expr_types()
        .values()
        .find(|ty| {
            matches!(ty, Ty::Array { family: Some(family), .. }
            if resolved.qualified_name_str(*family) == Some(key))
        })
        .unwrap()
        .clone()
}

#[test]
fn relocation_whitespace_and_unrelated_module_order_do_not_change_item_keys() {
    let identity = CrateIdentity::new("library", "version-1");
    let source = "module vendor; pub struct Value { pub bits: integer }";
    let (first, _) = resolved(&[("/first/lib.siox", source)], &identity);
    let (second, _) = resolved(
        &[
            (
                "/second/noise.siox",
                "module unrelated; pub struct Before {}",
            ),
            (
                "/moved/library.siox",
                "\n// moved\nmodule vendor; pub struct Value { pub bits: integer }",
            ),
        ],
        &identity,
    );
    let first_id = item(&first, "vendor", "Value", DefKind::Struct);
    let second_id = item(&second, "vendor", "Value", DefKind::Struct);
    assert_ne!(first_id, second_id);
    assert_eq!(
        first.persistent_id(first_id),
        second.persistent_id(second_id)
    );
}

#[test]
fn equal_leaf_names_in_modules_and_crate_versions_are_distinct() {
    let source = [
        ("a.siox", "module a; pub struct Value {}"),
        ("b.siox", "module b; pub struct Value {}"),
    ];
    let (one, _) = resolved(&source, &CrateIdentity::new("library", "version-1"));
    let a = item(&one, "a", "Value", DefKind::Struct);
    let b = item(&one, "b", "Value", DefKind::Struct);
    assert_ne!(one.persistent_id(a), one.persistent_id(b));
    let (two, _) = resolved(&source, &CrateIdentity::new("library", "version-2"));
    assert_ne!(
        one.persistent_id(a),
        two.persistent_id(item(&two, "a", "Value", DefKind::Struct))
    );
}

#[test]
fn import_aliases_and_reexports_keep_the_defining_identity() {
    let (resolved, modules) = resolved(
        &[
            ("base.siox", "module base; pub struct Value {}"),
            (
                "facade.siox",
                "module facade; pub use Renamed = base::Value;",
            ),
            (
                "app.siox",
                "module app; use Imported = facade::Renamed; fn take(value: Imported) {}",
            ),
        ],
        &CrateIdentity::new("library", ""),
    );
    let base = item(&resolved, "base", "Value", DefKind::Struct);
    let siox::syntax::ast::Item::Fn(function) = &modules[2].items[1] else {
        panic!("function");
    };
    let siox::syntax::ast::Type::Path(path) = function.params[0].ty.as_ref().unwrap() else {
        panic!("type path");
    };
    let imported = resolved.resolved(path.span).unwrap();
    assert_eq!(base, imported);
    assert_eq!(
        resolved.persistent_id(base),
        resolved.persistent_id(imported)
    );
}

#[test]
fn namespaces_and_enum_owners_prevent_equal_spelling_collisions() {
    let (resolved, _) = resolved(&[("names.siox", "module names; pub struct Marker {} pub attr Marker: integer for entity = 0; pub enum A { Same } pub enum B { Same }")], &CrateIdentity::new("library", ""));
    let ty = resolved
        .persistent_id(item(&resolved, "names", "Marker", DefKind::Struct))
        .unwrap();
    let attr = resolved
        .persistent_id(item(&resolved, "names", "Marker", DefKind::Attr))
        .unwrap();
    assert_ne!(ty, attr);
    assert!(matches!(
        attr.path,
        DefinitionPath::Named {
            namespace: DefinitionNamespace::Attribute,
            ..
        }
    ));
    let variants: Vec<_> = resolved
        .defs()
        .iter()
        .enumerate()
        .filter(|(_, definition)| definition.kind == DefKind::EnumVariant)
        .map(|(index, _)| resolved.persistent_id(DefId(index as u32)).unwrap())
        .collect();
    assert_eq!(variants.len(), 2);
    assert_ne!(variants[0], variants[1]);
}

#[test]
fn view_identity_includes_its_resolved_backing_declaration() {
    let (resolved, _) = resolved(&[("views.siox", "module views; pub struct A { pub value: integer } pub struct B { pub value: integer } pub view Source for A { value out } pub view Source for B { value out }")], &CrateIdentity::new("library", ""));
    let views: Vec<_> = resolved
        .defs()
        .iter()
        .enumerate()
        .filter(|(_, definition)| definition.kind == DefKind::View)
        .map(|(index, _)| resolved.persistent_id(DefId(index as u32)).unwrap())
        .collect();
    assert_eq!(views.len(), 2);
    assert_ne!(views[0], views[1]);
}

#[test]
fn generic_parameter_identity_uses_owner_and_position_not_parameter_spelling() {
    let identity = CrateIdentity::new("library", "");
    let (one, _) = resolved(
        &[(
            "one.siox",
            "module m; pub fn identity<T>(value: T) -> T { return value; }",
        )],
        &identity,
    );
    let (two, _) = resolved(
        &[(
            "two.siox",
            "module m; pub fn identity<U>(value: U) -> U { return value; }",
        )],
        &identity,
    );
    let t = one
        .persistent_id(item(&one, "m", "T", DefKind::Param))
        .unwrap();
    let u = two
        .persistent_id(item(&two, "m", "U", DefKind::Param))
        .unwrap();
    assert_eq!(t, u);
    assert!(matches!(
        t.path,
        DefinitionPath::GenericParameter { index: 0, .. }
    ));
    assert!(one
        .persistent_id(item(&one, "m", "value", DefKind::Local))
        .is_none());
}

#[test]
fn compiler_api_exposes_explicit_identity_without_changing_language_resolution() {
    let compiler = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"));
    let compilation = compiler.compile(
        CompileRequest::new(
            SourceInput::memory("/project/lib.siox", "module vendor; pub struct Value {}"),
            Emit::Metadata,
        )
        .with_crate_identity(CrateIdentity::new("unit", "build-v2")),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let resolved = compilation.resolved.unwrap();
    assert_eq!(
        resolved
            .persistent_id(item(&resolved, "vendor", "Value", DefKind::Struct))
            .unwrap()
            .crate_identity,
        CrateIdentity::new("unit", "build-v2")
    );
    for name in ["", "two::segments", "has spaces", "entity"] {
        let compilation = compiler.compile(
            CompileRequest::new(
                SourceInput::memory("/project/lib.siox", "module vendor;"),
                Emit::Metadata,
            )
            .with_crate_identity(CrateIdentity::new(name, "")),
        );
        assert_eq!(
            compilation.failure.unwrap().kind,
            FailureKind::Input,
            "{name}"
        );
    }
}

#[test]
fn imported_views_and_associated_owners_use_the_defining_crate_in_one_pipeline() {
    let compile = |consumer: &str, path: &str| {
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory("/consumer/lib.siox", "module app; use vendor::Bus; struct Holder { pub bus: Bus }"), Emit::Metadata)
            .with_crate_identity(CrateIdentity::new(consumer, "consumer-version"))
            .with_module_sources([ModuleSource::new("vendor", SourceInput::memory(path,
                "module vendor; pub struct Bus { pub value: integer } pub view Source for Bus { value out } pub trait Inspect<T> { fn inspect() -> integer; } impl Inspect<integer> for Bus Source { fn inspect() -> integer { return self.value; } } fn consume(value: integer) {} pub entity Device {} impl Device { let state: integer = 0; worker: process { let local: integer = state; consume(local); } process { let anonymous: integer = state; consume(anonymous); } }"))
                .with_crate_identity(CrateIdentity::new("vendor", "library-version"))]))
    };
    let first = compile("first", "/first/lib.siox");
    let second = compile("second", "/relocated/lib.siox");
    for compilation in [&first, &second] {
        assert!(
            compilation.succeeded(),
            "{} {:?}",
            compilation.render_diagnostics(),
            compilation.failure
        );
    }
    let first = first.resolved.unwrap();
    let second = second.resolved.unwrap();
    let keys = |resolved: &Resolved| {
        resolved
            .defs()
            .iter()
            .enumerate()
            .filter(|(_, definition)| definition.module.as_deref() == Some("vendor"))
            .filter_map(|(index, _)| resolved.persistent_id(DefId(index as u32)).cloned())
            .collect::<Vec<_>>()
    };
    assert!(!keys(&first).is_empty());
    assert_eq!(keys(&first), keys(&second));
    let references = |resolved: &Resolved| {
        resolved
            .defs()
            .iter()
            .enumerate()
            .filter(|(_, definition)| definition.module.as_deref() == Some("vendor"))
            .filter_map(
                |(index, _)| match resolved.persistent_reference(DefId(index as u32)) {
                    Some(PersistentReference::Local { owner, index }) => {
                        Some((owner.clone(), index))
                    }
                    _ => None,
                },
            )
            .collect::<Vec<_>>()
    };
    assert!(!references(&first).is_empty());
    assert_eq!(references(&first), references(&second));
    assert!(keys(&first)
        .iter()
        .all(|key| key.crate_identity == CrateIdentity::new("vendor", "library-version")));
    let view = first
        .persistent_id(item(&first, "vendor", "Source", DefKind::View))
        .unwrap();
    let DefinitionPath::Named {
        backing: Some(backing),
        ..
    } = &view.path
    else {
        panic!("view backing")
    };
    assert_eq!(
        backing.crate_identity,
        CrateIdentity::new("vendor", "library-version")
    );
}

#[test]
fn imported_nominal_type_projection_is_consumer_independent_and_version_specific() {
    let compile = |consumer: &str, version: &str, path: &str| {
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(SourceInput::memory("/consumer/lib.siox",
                "module app; use vendor::Word; fn take(value: Word<16>) -> Word<16> { return value; }"), Emit::Metadata)
                .with_crate_identity(CrateIdentity::new(consumer, "consumer-version"))
                .with_module_sources([ModuleSource::new("vendor", SourceInput::memory(path,
                    "module vendor; pub enum Element { Low, High } #[vector] pub struct Word([Element]);"))
                    .with_crate_identity(CrateIdentity::new("vendor", version))]))
    };
    let first = compile("first", "v1", "/one/vendor.siox");
    let relocated = compile("second", "v1", "/two/relocated.siox");
    let changed = compile("first", "v2", "/one/vendor.siox");
    let persistent = |compilation: &siox::compiler::Compilation| {
        assert!(
            compilation.succeeded(),
            "{} {:?}",
            compilation.render_diagnostics(),
            compilation.failure
        );
        let typed = compilation.typed.as_ref().unwrap();
        let resolved = compilation.resolved.as_ref().unwrap();
        typed
            .persistent_type(&family_type(typed, resolved, "vendor::Word"), resolved)
            .unwrap()
    };
    assert_eq!(persistent(&first), persistent(&relocated));
    assert_ne!(persistent(&first), persistent(&changed));
    let PersistentTy::Array {
        family: Some(family),
        ..
    } = persistent(&first)
    else {
        panic!("nominal array family")
    };
    assert_eq!(family.crate_identity, CrateIdentity::new("vendor", "v1"));
}

#[test]
fn function_binding_references_survive_relocation_and_definition_reallocation() {
    let source = "module m; const GLOBAL: integer = 1; fn compute<T>(a: integer, b: integer) -> integer { let value = a; if b == 0 { let value = b; value; } for i in 0..2 { let inner = i; inner; } return value + GLOBAL; } fn other(a: integer) -> integer { return a; }";
    let identity = CrateIdentity::new("library", "v1");
    let (first, _) = resolved(&[("/one/lib.siox", source)], &identity);
    let (second, _) = resolved(
        &[
            ("/two/noise.siox", "module noise; struct Before {}"),
            ("/moved/lib.siox", source),
        ],
        &identity,
    );
    let references = |resolved: &Resolved| {
        resolved
            .defs()
            .iter()
            .enumerate()
            .filter(|(_, definition)| definition.module.as_deref() == Some("m"))
            .filter_map(
                |(index, _)| match resolved.persistent_reference(DefId(index as u32)) {
                    Some(PersistentReference::Local { owner, index }) => {
                        Some((owner.clone(), index))
                    }
                    _ => None,
                },
            )
            .collect::<Vec<_>>()
    };
    assert_eq!(references(&first), references(&second));
    let compute = first
        .persistent_id(item(&first, "m", "compute", DefKind::Fn))
        .unwrap();
    let other = first
        .persistent_id(item(&first, "m", "other", DefKind::Fn))
        .unwrap();
    assert_eq!(
        references(&first)
            .iter()
            .filter(|(owner, _)| owner == compute)
            .count(),
        6
    );
    assert!(references(&first).contains(&(compute.clone(), 0)));
    assert!(references(&first).contains(&(other.clone(), 0)));
    assert_ne!(compute, other);
    for (index, definition) in first
        .defs()
        .iter()
        .enumerate()
        .filter(|(_, definition)| definition.module.as_deref() == Some("m"))
    {
        if definition.kind == DefKind::Local {
            assert!(first.persistent_id(DefId(index as u32)).is_none());
        }
    }
    let generic = item(&first, "m", "T", DefKind::Param);
    assert!(matches!(
        first.persistent_reference(generic),
        Some(PersistentReference::Item(_))
    ));
    let global = item(&first, "m", "GLOBAL", DefKind::Const);
    assert!(matches!(
        first.persistent_reference(global),
        Some(PersistentReference::Item(_))
    ));
    assert!(first.persistent_reference(DefId(u32::MAX)).is_none());
}

#[test]
fn receiver_parameters_and_impl_state_have_distinct_reference_domains() {
    let (resolved, _) = resolved(&[("m.siox", "module m; struct Device {} impl Device { let state: integer = 0; fn read(input: integer) -> integer { let result = input; self; return result + state; } }")], &CrateIdentity::new("library", "v1"));
    let method = resolved
        .persistent_id(item(&resolved, "m", "read", DefKind::Local))
        .unwrap();
    for (name, index) in [("self", 0), ("input", 1), ("result", 2)] {
        let id = item(&resolved, "m", name, DefKind::Local);
        assert_eq!(
            resolved.persistent_reference(id),
            Some(PersistentReference::Local {
                owner: method,
                index
            })
        );
        assert!(resolved.persistent_id(id).is_none());
    }
    let state = item(&resolved, "m", "state", DefKind::Local);
    assert!(matches!(
        resolved.persistent_reference(state),
        Some(PersistentReference::Item(_))
    ));
}

#[test]
fn statement_branch_shadowed_uses_get_separate_local_indices() {
    let (resolved, modules) = resolved(&[("m.siox", "module m; fn choose(a: integer) -> integer { if a == 0 { let value = 1; return value; } else { let value = 2; return value; } }")], &CrateIdentity::new("library", "v1"));
    let owner = resolved
        .persistent_id(item(&resolved, "m", "choose", DefKind::Fn))
        .unwrap();
    let values: Vec<_> = resolved
        .defs()
        .iter()
        .enumerate()
        .filter(|(_, definition)| definition.name == "value")
        .map(|(index, _)| resolved.persistent_reference(DefId(index as u32)).unwrap())
        .collect();
    assert_eq!(
        values,
        vec![
            PersistentReference::Local { owner, index: 1 },
            PersistentReference::Local { owner, index: 2 }
        ]
    );
    let siox::syntax::ast::Item::Fn(function) = &modules[0].items[0] else {
        panic!("function")
    };
    let siox::syntax::ast::Stmt::If(branches) = &function.body.as_ref().unwrap().stmts[0] else {
        panic!("branches")
    };
    let Some(siox::syntax::ast::ElseBranch::Block(other)) = branches.else_.as_deref() else {
        panic!("else branch")
    };
    for (branch, index) in [(&branches.then, 1), (other, 2)] {
        let siox::syntax::ast::Stmt::Return {
            value: Some(siox::syntax::ast::Expr::Path(path)),
            ..
        } = &branch.stmts[1]
        else {
            panic!("returned local")
        };
        assert_eq!(
            resolved.persistent_reference(resolved.resolved(path.span).unwrap()),
            Some(PersistentReference::Local { owner, index })
        );
    }
}

#[test]
fn process_references_have_impl_owned_keys_not_global_or_function_local_ids() {
    let source = "module m; entity Device {} impl Device { let state: integer = 0; named: process { let value = state; for i in 0..2 { let inner = i; inner; } value; } process { let value = state; value; } fn read(input: integer) -> integer { return input; } }";
    let identity = CrateIdentity::new("library", "v1");
    let (first, first_modules) = resolved(&[("/one/lib.siox", source)], &identity);
    let (second, second_modules) = resolved(
        &[
            ("/two/noise.siox", "module noise; struct Before {}"),
            ("/moved/lib.siox", source),
        ],
        &identity,
    );
    let keys = |resolved: &Resolved, modules: &[Module]| {
        modules
            .iter()
            .flat_map(|module| &module.items)
            .filter_map(|item| {
                if let siox::syntax::ast::Item::Impl(implementation) = item {
                    Some(implementation)
                } else {
                    None
                }
            })
            .flat_map(|implementation| &implementation.items)
            .filter_map(|item| {
                if let siox::syntax::ast::ImplItem::Process(process) = item {
                    Some(resolved.process_id(process.span).unwrap().clone())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    let owners = keys(&first, &first_modules);
    assert_eq!(owners, keys(&second, &second_modules));
    assert_eq!(owners.len(), 2);
    assert_ne!(owners[0], owners[1]);
    assert!(matches!(owners[0].path, DefinitionPath::Named { ref name, .. } if name == "named"));
    assert!(matches!(
        owners[1].path,
        DefinitionPath::AnonymousProcess { index: 0, .. }
    ));
    let locals: Vec<_> = first
        .defs()
        .iter()
        .enumerate()
        .filter(|(_, definition)| {
            definition.module.as_deref() == Some("m") && definition.kind == DefKind::Local
        })
        .filter_map(|(index, _)| first.persistent_reference(DefId(index as u32)))
        .collect();
    for (owner, index) in [
        (&owners[0], 0),
        (&owners[0], 1),
        (&owners[0], 2),
        (&owners[1], 0),
    ] {
        assert!(locals.contains(&PersistentReference::Local { owner, index }));
    }
    let function = first
        .persistent_id(item(&first, "m", "read", DefKind::Local))
        .unwrap();
    assert!(locals.contains(&PersistentReference::Local {
        owner: function,
        index: 0
    }));
    let state = item(&first, "m", "state", DefKind::Local);
    assert!(matches!(
        first.persistent_reference(state),
        Some(PersistentReference::Item(_))
    ));
    let siox::syntax::ast::Item::Impl(implementation) = &first_modules[0].items[1] else {
        panic!("impl")
    };
    assert!(first.implementation_id(implementation.span).is_some());
    assert!(first.process_id(implementation.span).is_none());
    for member in &implementation.items {
        if let siox::syntax::ast::ImplItem::Process(process) = member {
            assert!(first.implementation_id(process.span).is_none());
        }
    }
}

#[test]
fn named_members_do_not_renumber_anonymous_processes_and_split_impls_stay_distinct() {
    let first = "module m; entity Device {} impl Device { named: process {} process {} process {} } impl Device { process {} }";
    let changed = "module m; entity Device {} impl Device { let extra: integer = 1; process {} another: process {} named: process {} process {} } impl Device { process {} }";
    let identity = CrateIdentity::new("library", "v1");
    let (one, modules_one) = resolved(&[("one.siox", first)], &identity);
    let (two, modules_two) = resolved(&[("two.siox", changed)], &identity);
    let owners = |resolved: &Resolved, modules: &[Module]| {
        modules[0]
            .items
            .iter()
            .filter_map(|item| {
                if let siox::syntax::ast::Item::Impl(implementation) = item {
                    Some(implementation)
                } else {
                    None
                }
            })
            .flat_map(|implementation| &implementation.items)
            .filter_map(|item| {
                if let siox::syntax::ast::ImplItem::Process(process) = item {
                    Some(resolved.process_id(process.span).unwrap().clone())
                } else {
                    None
                }
            })
            .filter(
                |id| !matches!(&id.path, DefinitionPath::Named { name, .. } if name == "another"),
            )
            .collect::<std::collections::HashSet<_>>()
    };
    assert_eq!(owners(&one, &modules_one), owners(&two, &modules_two));
    assert_eq!(owners(&one, &modules_one).len(), 4);
}

#[test]
fn trait_and_impl_methods_with_equal_names_have_distinct_owners() {
    let (resolved, _) = resolved(
        &[(
            "methods.siox",
            r#"module methods;
        pub trait One { fn read<T>(value: T) -> T; }
        pub trait Two { fn read<T>(value: T) -> T; }
        pub struct A {}
        impl One for A { fn read<T>(value: T) -> T { return value; } }
        impl Two for A { fn read<T>(value: T) -> T { return value; } }
    "#,
        )],
        &CrateIdentity::new("library", ""),
    );
    let methods: std::collections::HashSet<_> = resolved
        .defs()
        .iter()
        .enumerate()
        .filter(|(_, definition)| definition.name == "read")
        .map(|(index, _)| resolved.persistent_id(DefId(index as u32)).unwrap())
        .collect();
    assert_eq!(methods.len(), 4);
    let parameters: std::collections::HashSet<_> = resolved
        .defs()
        .iter()
        .enumerate()
        .filter(|(_, definition)| definition.kind == DefKind::Param)
        .map(|(index, _)| resolved.persistent_id(DefId(index as u32)).unwrap())
        .collect();
    assert_eq!(parameters.len(), 4);
}

#[test]
fn impl_owner_keys_are_module_local_and_ignore_named_item_insertions() {
    let source = "module m; pub struct A {} impl A { fn run() -> integer { return 1; } }";
    let identity = CrateIdentity::new("library", "");
    let (one, first_modules) = resolved(&[("a.siox", source)], &identity);
    let (two, second_modules) = resolved(&[
        ("other.siox", "module other; pub struct B {} impl B { fn run() -> integer { return 2; } }"),
        ("moved.siox", "module m; pub struct Inserted {} pub struct A {} impl A { fn run() -> integer { return 1; } }"),
    ], &identity);
    let first = item(&one, "m", "run", DefKind::Local);
    let second = item(&two, "m", "run", DefKind::Local);
    assert_ne!(first, second);
    assert_eq!(one.persistent_id(first), two.persistent_id(second));
    let impl_span = |module: &Module| {
        module
            .items
            .iter()
            .find_map(|item| {
                let siox::syntax::ast::Item::Impl(implementation) = item else {
                    return None;
                };
                Some(implementation.span)
            })
            .unwrap()
    };
    assert_eq!(
        one.implementation_id(impl_span(&first_modules[0])),
        two.implementation_id(impl_span(&second_modules[1]))
    );
}

#[test]
fn impl_and_method_binders_preserve_identity_when_renamed() {
    let identity = CrateIdentity::new("library", "");
    let (one, _) = resolved(&[("one.siox", "module m; pub struct Container<X> {} impl<T> Container<T> { fn identity<U>(value: U) -> U { return value; } }")], &identity);
    let (two, _) = resolved(&[("two.siox", "module m; pub struct Container<X> {} impl<A> Container<A> { fn identity<B>(value: B) -> B { return value; } }")], &identity);
    for (old, new) in [("T", "A"), ("U", "B")] {
        assert_eq!(
            one.persistent_id(item(&one, "m", old, DefKind::Param)),
            two.persistent_id(item(&two, "m", new, DefKind::Param))
        );
        assert!(one
            .persistent_id(item(&one, "m", old, DefKind::Param))
            .is_some());
    }
}

#[test]
fn legacy_impl_binders_and_member_state_are_persistent_but_body_locals_are_not() {
    let (resolved, _) = resolved(&[("impl.siox", "module m; pub struct Container<X> {} trait Fetch { fn value() -> integer; } impl<T> Fetch for Container<T> { let retained: integer = 1; fn value() -> integer { let temporary: integer = 2; return temporary; } }")], &CrateIdentity::new("library", ""));
    assert!(resolved
        .persistent_id(item(&resolved, "m", "T", DefKind::Param))
        .is_some());
    assert!(resolved
        .persistent_id(item(&resolved, "m", "retained", DefKind::Local))
        .is_some());
    assert!(resolved
        .persistent_id(item(&resolved, "m", "temporary", DefKind::Local))
        .is_none());
}

#[test]
fn checked_trait_contracts_retain_distinct_method_identities_and_defaults() {
    use siox::syntax::ast::Item;
    let (resolved, modules) = resolved(
        &[
            ("a.siox", "module a; pub trait Contract { fn required(); fn fallback() {} }"),
            ("b.siox", "module b; pub trait Contract { fn other(); }"),
            ("consumer.siox", "module consumer; use Imported = a::Contract; struct Device {} impl Imported for Device { fn required() {} }"),
        ],
        &CrateIdentity::new("library", ""),
    );
    let mut sink = DiagnosticSink::new();
    siox::types::check(&modules, &resolved, &mut sink);
    // The checker borrows the original contract instead of publishing a
    // second registry. Follow the source declarations to their exact IDs.
    for (module, expected) in [
        ("a", &[("required", false), ("fallback", true)][..]),
        ("b", &[("other", false)][..]),
    ] {
        let owner = item(&resolved, module, "Contract", DefKind::Trait);
        let contract = modules
            .iter()
            .flat_map(|m| &m.items)
            .find_map(|decl| match decl {
                Item::Trait(contract) if resolved.declared(contract.name.span) == Some(owner) => {
                    Some(contract)
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(contract.items.len(), expected.len());
        for (method, &(name, defaulted)) in contract.items.iter().zip(expected) {
            let id = resolved.declared(method.name.span).unwrap();
            assert_eq!(id, item(&resolved, module, name, DefKind::Local));
            assert_eq!(method.body.is_some(), defaulted);
            let key = resolved.persistent_id(id).unwrap();
            let DefinitionPath::Named {
                parent: Some(parent),
                ..
            } = &key.path
            else {
                panic!("expected an associated method identity: {key:?}");
            };
            assert_eq!(
                parent.as_ref(),
                &resolved.persistent_id(owner).unwrap().path
            );
        }
    }
    let errors: Vec<_> = sink
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == siox::diag::Severity::Error)
        .collect();
    // Resolution reports a missing required method now, so the consumer
    // provides it and the checked contract must type-check cleanly.
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn checked_array_families_keep_defining_identity_through_imports_and_derivation() {
    let (resolved, typed) = checked(
        &[
            ("a.siox", "module a; pub enum Element { Low, High } #[vector] pub struct Word([Element]);"),
            ("b.siox", "module b; pub enum Element { Low, High } #[vector] pub struct Word([Element]);"),
            ("app.siox", "module app; use Imported = a::Word; struct Derived(Imported); fn first(value: Imported<16>) -> Imported<16> { return value; } fn second(value: b::Word<16>) -> b::Word<16> { return value; } fn third(value: Derived<16>) -> Derived<16> { return value; }"),
        ],
        &CrateIdentity::new("library", "v1"),
    );
    for (key, module, name) in [
        ("a::Word", "a", "Word"),
        ("b::Word", "b", "Word"),
        ("app::Derived", "app", "Derived"),
    ] {
        let id = item(&resolved, module, name, DefKind::Struct);
        let PersistentTy::Array { family, len, .. } = typed
            .persistent_type(&family_type(&typed, &resolved, key), &resolved)
            .unwrap()
        else {
            panic!("array");
        };
        assert_eq!(family.as_ref(), resolved.persistent_id(id));
        assert_eq!(len, 16);
    }
    assert_ne!(
        typed.persistent_type(&family_type(&typed, &resolved, "a::Word"), &resolved),
        typed.persistent_type(&family_type(&typed, &resolved, "b::Word"), &resolved),
    );
}

#[test]
fn persistent_checked_types_survive_relocation_and_distinguish_crate_versions() {
    let source = "module m; pub enum Element { Low, High } #[vector] pub struct Word([Element]); fn take(value: Word<16>) -> Word<16> { return value; }";
    let identity = CrateIdentity::new("library", "v1");
    let (first, first_typed) = checked(&[("original.siox", source)], &identity);
    let (second, second_typed) = checked(
        &[
            ("noise.siox", "module noise; struct Before {}"),
            ("relocated.siox", source),
        ],
        &identity,
    );
    let (third, third_typed) = checked(
        &[("version.siox", source)],
        &CrateIdentity::new("library", "v2"),
    );
    let first_ty = family_type(&first_typed, &first, "m::Word");
    let second_ty = family_type(&second_typed, &second, "m::Word");
    assert_ne!(first_ty, second_ty, "element DefIds are session-local");
    let persistent = first_typed.persistent_type(&first_ty, &first).unwrap();
    assert_eq!(
        persistent,
        second_typed.persistent_type(&second_ty, &second).unwrap()
    );
    assert_ne!(
        persistent,
        third_typed
            .persistent_type(&family_type(&third_typed, &third, "m::Word"), &third)
            .unwrap()
    );
}

#[test]
fn persistent_types_preserve_nested_shapes_bounds_and_primitives() {
    let (resolved, typed) = checked(
        &[(
            "m.siox",
            "module m; pub enum Element { Low, High } #[vector] pub struct Word([Element]);",
        )],
        &CrateIdentity::new("library", ""),
    );
    let nominal = Ty::named(item(&resolved, "m", "Element", DefKind::Enum));
    let packed = Ty::Array {
        elem: Box::new(nominal),
        len: 32,
        family: Some(item(&resolved, "m", "Word", DefKind::Struct)),
        low: -8,
    };
    let shape = Ty::Tuple(vec![
        packed.clone(),
        Ty::Array {
            elem: Box::new(Ty::Tuple(vec![Ty::Integer, Ty::Real, Ty::Char])),
            len: 3,
            family: None,
            low: 5,
        },
        Ty::Void,
    ]);
    let PersistentTy::Tuple(elements) = typed.persistent_type(&shape, &resolved).unwrap() else {
        panic!("tuple");
    };
    let PersistentTy::Array { low, family, .. } = &elements[0] else {
        panic!("packed");
    };
    assert_eq!(*low, -8);
    assert!(family.is_some());
    assert_eq!(
        elements[1],
        PersistentTy::Array {
            elem: Box::new(PersistentTy::Tuple(vec![
                PersistentTy::Integer,
                PersistentTy::Real,
                PersistentTy::Char
            ])),
            len: 3,
            family: None,
            low: 5
        }
    );
    assert_eq!(elements[2], PersistentTy::Void);
    let Ty::Array {
        elem, len, family, ..
    } = packed
    else {
        unreachable!()
    };
    let other_format = Ty::Array {
        elem,
        len,
        family,
        low: -4,
    };
    assert_ne!(
        elements[0],
        typed.persistent_type(&other_format, &resolved).unwrap()
    );
}

#[test]
fn persistent_types_reject_unchecked_types_and_never_guess_family_leaf_names() {
    let (resolved, typed) = checked(
        &[(
            "m.siox",
            "module m; enum Element { Low, High } #[vector] struct Word([Element]);",
        )],
        &CrateIdentity::new("library", ""),
    );
    assert_eq!(
        typed.persistent_type(&Ty::Error, &resolved),
        Err(TypeIdentityError::UncheckedType)
    );
    assert_eq!(
        typed.persistent_type(&Ty::named(DefId(u32::MAX)), &resolved),
        Err(TypeIdentityError::MissingDefinition(DefId(u32::MAX)))
    );
    // A family is a checked declaration identity; any other declaration,
    // whatever it is called, is not one.
    let element = item(&resolved, "m", "Element", DefKind::Enum);
    let guessed = Ty::Array {
        elem: Box::new(Ty::Integer),
        len: 8,
        family: Some(element),
        low: 0,
    };
    assert_eq!(
        typed.persistent_type(&guessed, &resolved),
        Err(TypeIdentityError::UnknownArrayFamily(element))
    );
    let nested_error = Ty::Tuple(vec![
        Ty::Integer,
        Ty::Array {
            elem: Box::new(Ty::Error),
            len: 8,
            family: None,
            low: 0,
        },
    ]);
    assert_eq!(
        typed.persistent_type(&nested_error, &resolved),
        Err(TypeIdentityError::UncheckedType)
    );
}

#[test]
fn portable_types_restore_consumer_allocations_and_canonical_family_keys() {
    let identity = CrateIdentity::new("library", "version-1");
    let source = "module m; pub enum Element { Low, High } #[vector] pub struct Word([Element]); pub struct Value { pub bits: integer }";
    let (producer, producer_types) = checked(&[("/producer/lib.siox", source)], &identity);
    let (consumer, consumer_types) = checked(
        &[
            ("/consumer/noise.siox", "module noise; struct Before {}"),
            ("/relocated/lib.siox", source),
            ("/consumer/app.siox", "module app; use Imported = m::Word; fn copy(value: Imported<8>) -> Imported<8> { return value; }"),
        ],
        &identity,
    );
    assert_ne!(
        item(&producer, "m", "Element", DefKind::Enum),
        item(&consumer, "m", "Element", DefKind::Enum)
    );
    let shape = |resolved: &Resolved| {
        Ty::Tuple(vec![
            Ty::Array {
                elem: Box::new(Ty::named(item(resolved, "m", "Element", DefKind::Enum))),
                len: 32,
                family: Some(item(resolved, "m", "Word", DefKind::Struct)),
                low: -8,
            },
            Ty::named(item(resolved, "m", "Value", DefKind::Struct)),
            Ty::Array {
                elem: Box::new(Ty::Tuple(vec![Ty::Integer, Ty::Real, Ty::Char])),
                len: 3,
                family: None,
                low: 5,
            },
            Ty::Array {
                elem: Box::new(Ty::Char),
                len: 0,
                family: None,
                low: 0,
            },
            Ty::Void,
        ])
    };
    let portable = producer_types
        .persistent_type(&shape(&producer), &producer)
        .unwrap();
    let context = TypeImportContext::new(&consumer_types, &consumer).unwrap();
    let restored = context.restore(&portable).unwrap();
    assert_eq!(restored, shape(&consumer));
    assert_eq!(
        consumer_types
            .persistent_type(&restored, &consumer)
            .unwrap(),
        portable
    );
    assert_eq!(
        context
            .restore(&PersistentTy::Named(
                producer
                    .persistent_id(item(&producer, "m", "Element", DefKind::Enum))
                    .unwrap()
                    .clone(),
                vec![],
            ))
            .unwrap(),
        Ty::named(item(&consumer, "m", "Element", DefKind::Enum))
    );
}

#[test]
fn imported_type_restoration_requires_the_library_version_not_consumer_identity() {
    let compile = |consumer, version| {
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory(
                    "/app.siox",
                    "module app; use vendor::Word; struct Wrapper { value: Word<8> }",
                ),
                Emit::Metadata,
            )
            .with_crate_identity(CrateIdentity::new(consumer, "consumer-build"))
            .with_module_sources([ModuleSource::new(
                "vendor",
                SourceInput::memory(
                    "/vendor.siox",
                    "module vendor; pub enum Element { Low, High } #[vector] pub struct Word([Element]);",
                ),
            )
            .with_crate_identity(CrateIdentity::new("vendor", version))]),
        )
    };
    let producer = compile("producer", "library-v1");
    let consumer = compile("consumer", "library-v1");
    let changed = compile("consumer", "library-v2");
    for compilation in [&producer, &consumer, &changed] {
        assert!(
            compilation.succeeded(),
            "{}",
            compilation.render_diagnostics()
        );
    }
    let producer_resolved = producer.resolved.as_ref().unwrap();
    let identity = producer_resolved
        .persistent_id(item(producer_resolved, "vendor", "Word", DefKind::Struct))
        .unwrap()
        .clone();
    let portable = PersistentTy::Array {
        elem: Box::new(PersistentTy::Named(
            producer_resolved
                .persistent_id(item(producer_resolved, "vendor", "Element", DefKind::Enum))
                .unwrap()
                .clone(),
            vec![],
        )),
        len: 8,
        family: Some(identity.clone()),
        low: 0,
    };
    let consumer_resolved = consumer.resolved.as_ref().unwrap();
    let consumer_types = consumer.typed.as_ref().unwrap();
    let restored = TypeImportContext::new(consumer_types, consumer_resolved)
        .unwrap()
        .restore(&portable)
        .unwrap();
    assert_eq!(
        consumer_types
            .persistent_type(&restored, consumer_resolved)
            .unwrap(),
        portable
    );
    let changed_context = TypeImportContext::new(
        changed.typed.as_ref().unwrap(),
        changed.resolved.as_ref().unwrap(),
    )
    .unwrap();
    assert!(matches!(
        changed_context.restore(&portable),
        Err(TypeImportError::MissingDefinition(_))
    ));
    assert_eq!(
        changed_context.restore(&PersistentTy::Named(identity.clone(), vec![])),
        Err(TypeImportError::MissingDefinition(Box::new(identity)))
    );
}

#[test]
fn portable_type_restoration_rejects_value_attribute_and_generic_parameter_ids() {
    let (resolved, typed) = checked(&[("m.siox", "module m; const NUMBER: integer = 1; attr marker: integer for entity = 0; fn identity<T>(value: T) -> T { return value; }")], &CrateIdentity::new("library", "v1"));
    let context = TypeImportContext::new(&typed, &resolved).unwrap();
    for (name, kind) in [
        ("NUMBER", DefKind::Const),
        ("marker", DefKind::Attr),
        ("identity", DefKind::Fn),
        ("T", DefKind::Param),
    ] {
        let identity = resolved
            .persistent_id(item(&resolved, "m", name, kind))
            .unwrap()
            .clone();
        assert_eq!(
            context.restore(&PersistentTy::Named(identity.clone(), vec![])),
            Err(TypeImportError::NotAType(Box::new(identity)))
        );
    }
}

#[test]
fn portable_type_restoration_requires_checked_nominal_family_registration() {
    let (resolved, typed) = checked(
        &[(
            "m.siox",
            "module m; enum Element { Low, High } #[vector] struct Word([Element]); struct Plain {}",
        )],
        &CrateIdentity::new("library", "v1"),
    );
    for (types, name) in [(&typed, "Plain"), (&Typed::default(), "Word")] {
        let context = TypeImportContext::new(types, &resolved).unwrap();
        let identity = resolved
            .persistent_id(item(&resolved, "m", name, DefKind::Struct))
            .unwrap()
            .clone();
        let portable = PersistentTy::Array {
            elem: Box::new(PersistentTy::Integer),
            len: 8,
            family: Some(identity.clone()),
            low: 0,
        };
        assert_eq!(
            context.restore(&portable),
            Err(TypeImportError::UnknownArrayFamily(Box::new(identity)))
        );
    }
}

#[test]
fn type_import_context_rejects_a_registry_from_a_different_resolution() {
    let identity = CrateIdentity::new("library", "v1");
    let source = "module m; enum Element { Low, High } #[vector] struct Word([Element]);";
    let (_, typed) = checked(&[("m.siox", source)], &identity);
    let (other, _) = checked(
        &[
            ("noise.siox", "module noise; struct Before {}"),
            ("m.siox", source),
        ],
        &identity,
    );
    assert!(matches!(
        TypeImportContext::new(&typed, &other),
        Err(TypeImportError::InvalidArrayFamily(_))
    ));
}

#[test]
fn type_import_context_rejects_duplicate_persistent_definitions() {
    let mut sources = SourceMap::new();
    let mut sink = DiagnosticSink::new();
    let text = "module m; struct Duplicate {} struct Duplicate {}";
    let file = sources.add("duplicate.siox", text);
    let tokens = Lexer::new(file, text).tokenize(&mut sink);
    let module = Parser::new(text, tokens, &mut sink).parse_module();
    let resolved = resolve::resolve_with_crate(
        &mut [module],
        &mut sink,
        &CrateIdentity::new("library", "v1"),
    );
    assert!(sink.has_errors());
    assert!(matches!(
        TypeImportContext::new(&Typed::default(), &resolved),
        Err(TypeImportError::AmbiguousDefinition(_))
    ));
}

#[test]
fn generic_type_arguments_and_value_arguments_survive_import() {
    use siox::syntax::ast::{self, Item, Stmt};
    use siox::types::{PersistentConstant, PersistentTypeArgument};

    // Obtain each application from the checker, including the original
    // declaration IDs for its type and value parameters.
    let identity = CrateIdentity::new("library", "v1");
    let source = "module m;
        pub struct Pair<T, N: integer> { pub first: T }
        pub struct Unit {}
        fn three(x: Pair<Unit, 3>) -> Pair<Unit, 3> { return x; }
        fn seven(x: Pair<Unit, 7>) -> Pair<Unit, 7> { return x; }";
    let check = |sources: &[(&str, &str)]| {
        let (resolved, modules) = resolved(sources, &identity);
        let mut sink = DiagnosticSink::new();
        let typed = siox::types::check(&modules, &resolved, &mut sink);
        assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
        let application = |name| {
            let code = modules
                .iter()
                .flat_map(|module| &module.items)
                .find_map(|item| match item {
                    Item::Fn(function) if function.name.text == name => function.body.as_ref(),
                    _ => None,
                })
                .unwrap();
            let [Stmt::Return {
                value: Some(value), ..
            }] = code.stmts.as_slice()
            else {
                panic!("expected a single return");
            };
            typed.expr_type(ast::expr_span(value)).unwrap().clone()
        };
        let three = application("three");
        let seven = application("seven");
        (resolved, typed, three, seven)
    };
    let (producer, producer_types, three, seven) = check(&[("/producer/lib.siox", source)]);
    let (consumer, consumer_types, consumer_three, _) = check(&[
        ("/consumer/noise.siox", "module noise; struct Before {}"),
        ("/relocated/lib.siox", source),
    ]);
    assert_ne!(three, consumer_three, "IDs are local to each resolution");
    let portable = producer_types.persistent_type(&three, &producer).unwrap();
    let context = TypeImportContext::new(&consumer_types, &consumer).unwrap();
    assert_eq!(context.restore(&portable).unwrap(), consumer_three);
    assert_ne!(
        portable,
        producer_types.persistent_type(&seven, &producer).unwrap()
    );
    let PersistentTy::Named(owner, arguments) = portable else {
        panic!("expected a portable nominal application");
    };
    assert_eq!(
        owner,
        *producer
            .persistent_id(item(&producer, "m", "Pair", DefKind::Struct))
            .unwrap()
    );
    let [(_, PersistentTypeArgument::Type(PersistentTy::Named(unit, _))), (_, PersistentTypeArgument::Value(PersistentConstant::Integer(3)))] =
        arguments.as_slice()
    else {
        panic!("expected declaration-bound type and integer arguments: {arguments:?}");
    };
    assert_eq!(
        unit,
        producer
            .persistent_id(item(&producer, "m", "Unit", DefKind::Struct))
            .unwrap()
    );
    assert_eq!(
        producer_types
            .persistent_type(&Ty::Natural, &producer)
            .unwrap(),
        PersistentTy::Natural
    );
}
