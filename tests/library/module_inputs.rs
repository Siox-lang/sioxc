//! Exact project-tool inputs must use the ordinary compiler pipeline.

use siox::compiler::{CompileRequest, Compiler, Emit, FailureKind, ModuleSource, SourceInput};

fn compiler() -> Compiler {
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
}

fn module(name: &str, source: &str) -> ModuleSource {
    ModuleSource::new(
        name,
        SourceInput::memory(format!("/external/{name}.siox"), source),
    )
}

fn request(source: &str) -> CompileRequest {
    CompileRequest::new(
        SourceInput::memory("/project/app.siox", source),
        Emit::Metadata,
    )
}

#[test]
fn exact_transitive_sources_load_without_a_project_directory_scan() {
    let compilation = compiler().compile(request(
        "module app; use vendor::calc::answer; entity E { value: integer out } impl E { value = answer(); }",
    ).with_module_sources([
        module("vendor::calc", "module vendor::calc; use vendor::helper::base; pub fn answer() -> integer { return base() + 2; }"),
        module("vendor::helper", "module vendor::helper; pub fn base() -> integer { return 40; }"),
        module("unused", "not valid source and never imported"),
    ]));
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    assert_eq!(compilation.stats.signals, Some(1));
    assert!(compilation.modules.iter().any(|module| {
        compilation.sources.get(module.span.file).unwrap().name == "/external/vendor::helper.siox"
    }));
    assert!(!compilation
        .modules
        .iter()
        .any(|module| module.path.segments[0].text == "unused"));
}

#[test]
fn a_namespace_declaration_does_not_load_its_parent_as_a_dependency() {
    let compilation = compiler().compile(
        request("module vendor::app; const VALUE: integer = 42;")
            .with_module_sources([module("vendor", "malformed and unreferenced parent source")]),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
}

#[test]
fn supplied_modules_support_fully_qualified_references_without_an_import() {
    let compilation = compiler().compile(request(
        "module app; entity E { value: integer out } impl E { value = vendor::calc::answer(); }",
    ).with_module_sources([module("vendor::calc", "module vendor::calc; pub fn answer() -> integer { return 42; }")]));
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
}

#[test]
fn explicit_overlay_is_authoritative_over_a_disk_module() {
    let dir = std::env::temp_dir().join(format!("siox_module_overlay_{}", std::process::id()));
    std::fs::create_dir_all(dir.join("vendor")).unwrap();
    let path = dir.join("vendor/calc.siox");
    std::fs::write(
        &path,
        "module vendor::calc; this disk text must not be parsed",
    )
    .unwrap();
    let compilation = compiler().compile(CompileRequest::new(
        SourceInput::memory(dir.join("app.siox"), "module app; use vendor::calc::answer; entity E { value: integer out } impl E { value = answer(); }"),
        Emit::Metadata,
    ).with_module_sources([ModuleSource::new("vendor::calc", SourceInput::memory(&path, "module vendor::calc; pub fn answer() -> integer { return 42; }"))]));
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("must not be parsed"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn supplied_memory_keeps_dependency_diagnostic_origins() {
    let compilation = compiler().compile(
        request("module app; use vendor::bad::Broken;").with_module_sources([module(
            "vendor::bad",
            "module vendor::bad; pub struct Broken { value: Missing }",
        )]),
    );
    assert!(!compilation.succeeded());
    let diagnostic = compilation
        .diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.code == Some(siox::diag::codes::UNKNOWN_NAME))
        .unwrap();
    let source = compilation
        .sources
        .get(diagnostic.primary.unwrap().file)
        .unwrap();
    assert_eq!(source.name, "/external/vendor::bad.siox");
    assert!(source.text.contains("value: Missing"));
}

#[test]
fn declaration_must_match_the_explicit_module_name() {
    let compilation = compiler().compile(
        request("module app; use vendor::calc::answer;").with_module_sources([module(
            "vendor::calc",
            "module other; pub fn answer() -> integer { return 42; }",
        )]),
    );
    let diagnostics = compilation.render_diagnostics();
    assert!(!compilation.succeeded());
    assert!(
        diagnostics.contains("declares `module other`"),
        "{diagnostics}"
    );
    assert!(diagnostics.contains("vendor::calc"), "{diagnostics}");
    assert!(
        diagnostics.contains("/external/vendor::calc.siox"),
        "{diagnostics}"
    );
}

#[test]
fn missing_explicit_input_is_a_host_input_failure_not_a_silent_fallback() {
    let path =
        std::env::temp_dir().join(format!("siox_missing_explicit_{}.siox", std::process::id()));
    let compilation = compiler().compile(
        request("module app; use vendor::calc::answer;")
            .with_module_sources([ModuleSource::new("vendor::calc", SourceInput::path(&path))]),
    );
    let failure = compilation.failure.unwrap();
    assert_eq!(failure.kind, FailureKind::Input);
    assert!(failure.message.contains("explicit module `vendor::calc`"));
    assert!(failure.message.contains(&path.display().to_string()));
}

#[test]
fn invalid_ambiguous_and_reserved_inputs_are_rejected() {
    for name in [
        "",
        "a::::b",
        "a::",
        "::a",
        " a",
        "a ",
        "a.b",
        "entity",
        "std",
        "std::logic",
        "core::ops",
    ] {
        let compilation =
            compiler().compile(request("module app;").with_module_sources([module(name, "")]));
        assert_eq!(
            compilation.failure.unwrap().kind,
            FailureKind::Input,
            "{name}"
        );
    }
    let duplicate = compiler().compile(
        request("module app;").with_module_sources([module("vendor", ""), module("vendor", "")]),
    );
    assert!(duplicate
        .failure
        .unwrap()
        .message
        .contains("duplicate explicit module"));
    let aliases = compiler().compile(request("module app;").with_module_sources([
        ModuleSource::new("one", SourceInput::memory("/external/shared.siox", "")),
        ModuleSource::new("two", SourceInput::memory("/external/shared.siox", "")),
    ]));
    assert!(aliases
        .failure
        .unwrap()
        .message
        .contains("both `one` and `two`"));
}

#[test]
fn explicit_imports_discover_transitive_custom_operator_precedence() {
    let compilation = compiler().compile(
        request(
            r#"
        module app; use vendor::api::Flag;
        entity E { value: Bool out }
        impl E { value = Flag::On unless Flag::Off and Flag::On ^^ Flag::Off; }
    "#,
        )
        .with_module_sources([
            module(
                "vendor::api",
                "module vendor::api; pub use vendor::operators::Flag;",
            ),
            module(
                "vendor::operators",
                r#"
            module vendor::operators; use std::ops::BinaryOperator;
            pub enum Flag { Off, On }
            impl BinaryOperator<"unless", Flag, Bool> for Flag {
                attr precedence = 45; fn apply(rhs: Flag) -> Bool { return true; }
            }
            impl BinaryOperator<"^^", Flag, Bool> for Flag {
                attr precedence = 44; fn apply(rhs: Flag) -> Bool { return true; }
            }
        "#,
            ),
        ]),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
}

#[cfg(feature = "llvm")]
#[test]
fn explicit_disk_sources_work_in_native_cli_and_keep_paths_with_spaces() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("siox_explicit_modules_{}", std::process::id()));
    std::fs::create_dir_all(dir.join("dependency files")).unwrap();
    let dependency = dir.join("dependency files/arbitrary name.siox");
    std::fs::write(
        &dependency,
        "module vendor::calc; pub fn answer() -> integer { return 42; }",
    )
    .unwrap();
    let entry = dir.join("app.siox");
    std::fs::write(&entry, "module app; use vendor::calc::answer; #[test] entity T {} impl T { process { assert!(answer() == 42, \"explicit dependency\"); } }").unwrap();
    let binary = dir.join("test-binary");
    let build = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .arg(&entry)
        .args([
            "--test",
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--module",
        ])
        .arg(format!("vendor::calc={}", dependency.display()))
        .arg("--out")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&binary).current_dir(&dir).output().unwrap();
    assert!(
        run.status.success(),
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    for mapping in ["vendor", "=file.siox", "vendor="] {
        let invalid = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .arg(&entry)
            .args(["--module", mapping])
            .output()
            .unwrap();
        assert!(!invalid.status.success(), "{mapping}");
        assert!(String::from_utf8_lossy(&invalid.stderr).contains("NAME=PATH"));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_explicit_module_is_a_library_root_for_its_submodules() {
    // `--module fifo=<dep>/src/lib.siox` finds `fifo::sync` at
    // `<dep>/src/sync.siox`, as rustc reads a crate root's submodules beside
    // `lib.rs`; the entry's own directory holds no copy.
    let dir = std::env::temp_dir().join(format!("siox_library_root_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("dep/src")).unwrap();
    std::fs::create_dir_all(dir.join("app")).unwrap();
    let library = dir.join("dep/src/lib.siox");
    std::fs::write(
        &library,
        "module fifo; use fifo::sync::depth; pub fn size() -> integer { return depth() * 2; }",
    )
    .unwrap();
    std::fs::write(
        dir.join("dep/src/sync.siox"),
        "module fifo::sync; pub fn depth() -> integer { return 4; } \
         #[test] entity SyncTest {} impl SyncTest { process { assert!(false, \"dependency\"); } }",
    )
    .unwrap();
    let entry = dir.join("app/main.siox");
    std::fs::write(
        &entry,
        "module app; use fifo::size; #[test] entity Own {} impl Own { process { assert!(size() == 8, \"size\"); } }",
    )
    .unwrap();
    let compilation = compiler().compile(
        CompileRequest::new(SourceInput::path(&entry), Emit::TestPlan)
            .with_module_sources([ModuleSource::new("fifo", SourceInput::path(&library))]),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    assert!(compilation.modules.iter().any(|module| {
        compilation.sources.get(module.span.file).unwrap().name
            == dir.join("dep/src/sync.siox").display().to_string()
    }));
    assert_eq!(
        compilation.artifact,
        Some(siox::compiler::Artifact::Text("app::Own\n".into()))
    );
}

#[test]
fn the_entry_module_is_a_library_root_too() {
    // A dependency compiled on its own (`sioxc /dep/src/lib.siox`) finds its
    // submodules where its dependents do, beside the root file.
    let dir = std::env::temp_dir().join(format!("siox_entry_root_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let library = dir.join("lib.siox");
    std::fs::write(
        &library,
        "module fifo; use fifo::sync::depth; pub fn size() -> integer { return depth(); }",
    )
    .unwrap();
    std::fs::write(
        dir.join("sync.siox"),
        "module fifo::sync; pub fn depth() -> integer { return 4; }",
    )
    .unwrap();
    let compilation = compiler().compile(CompileRequest::new(
        SourceInput::path(&library),
        Emit::Metadata,
    ));
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
}

#[test]
fn a_dependency_s_lints_are_reported_by_its_own_compilation_only() {
    // As rustc never reports an upstream crate's lints: `-D warnings` on a
    // dependent does not fail on a warning inside a dependency, while the
    // dependency compiled on its own still reports it.
    use siox::diag::lints::Level;
    let dependency =
        "module vendor; use std::math::abs; pub fn value(x: integer) -> integer { return x + 3; }";
    let deny = || vec![(Level::Deny, "warnings".to_string())];
    let alone = compiler().compile(
        CompileRequest::new(
            SourceInput::memory("/vendor/lib.siox", dependency),
            Emit::Metadata,
        )
        .with_lint_levels(deny()),
    );
    assert!(alone.diagnostics.has_errors(), "the lint must exist");
    let dependent = compiler().compile(
        request(
            "module app; use vendor::value; entity E { v: integer out } impl E { v = value(1); }",
        )
        .with_module_sources([module("vendor", dependency)])
        .with_lint_levels(deny()),
    );
    assert!(
        dependent.succeeded(),
        "{} {:?}",
        dependent.render_diagnostics(),
        dependent.failure
    );
    assert!(dependent.diagnostics.diagnostics().is_empty());
}

#[test]
fn a_renamed_library_is_mounted_under_its_alias() {
    // Cargo's `serial = { package = "my-uart" }`: `--module serial=…` names a
    // library declaring `module my_uart`. The dependent sees only `serial`;
    // the library's own `my_uart::…` paths follow it there.
    let dir = std::env::temp_dir().join(format!("siox_renamed_library_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("uart/src")).unwrap();
    let library = dir.join("uart/src/lib.siox");
    std::fs::write(
        &library,
        "module my_uart; use my_uart::rates::fast; \
         #[cfg(feature = \"turbo\")] pub fn baud() -> integer { return fast() * 2; } \
         #[cfg(not(feature = \"turbo\"))] pub fn baud() -> integer { return my_uart::rates::fast(); }",
    )
    .unwrap();
    std::fs::write(
        dir.join("uart/src/rates.siox"),
        "module my_uart::rates; pub fn fast() -> integer { return 115200; }",
    )
    .unwrap();
    let entry = dir.join("app.siox");
    let compile = |entry_source: &str, cfg: &[&str]| {
        std::fs::write(&entry, entry_source).unwrap();
        compiler().compile(
            CompileRequest::new(SourceInput::path(&entry), Emit::TestPlan)
                .with_module_sources([ModuleSource::new("serial", SourceInput::path(&library))
                    .with_cfg(cfg.iter().map(|option| option.to_string()))]),
        )
    };
    let uses = "module app; use serial::baud; \
                #[test] entity Rate {} impl Rate { process { assert!(baud() == 230400, \"rate\"); } }";
    let compilation = compile(uses, &["feature=\"turbo\""]);
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    assert_eq!(
        compilation.artifact,
        Some(siox::compiler::Artifact::Text("app::Rate\n".into()))
    );
    let plain = compile(uses.replace("230400", "115200").as_str(), &[]);
    assert!(plain.succeeded(), "{}", plain.render_diagnostics());
    // The package's own name is not visible to the dependent.
    let own_name = compile("module app; use my_uart::baud;", &[]);
    assert!(!own_name.succeeded());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn renamed_mounts_keep_definitions_and_generic_argument_binders_portable() {
    use siox::compiler::Compilation;
    use siox::resolve::{CrateIdentity, PersistentDefId};
    use siox::syntax::ast::{expr_span, ImplItem, Item, Stmt};
    use siox::types::{Ty, TypeImportContext, TypeImportError};

    fn returned_type(compilation: &Compilation) -> &Ty {
        let value = compilation
            .entry()
            .unwrap()
            .items
            .iter()
            .find_map(|item| {
                let Item::Fn(function) = item else {
                    return None;
                };
                let Stmt::Return {
                    value: Some(value), ..
                } = function.body.as_ref()?.stmts.first()?
                else {
                    return None;
                };
                Some(value)
            })
            .expect("fixture return expression");
        compilation
            .typed
            .as_ref()
            .unwrap()
            .expr_type(expr_span(value))
            .unwrap()
    }

    fn method_identity(compilation: &Compilation) -> &PersistentDefId {
        let resolved = compilation.resolved.as_ref().unwrap();
        let method = compilation
            .modules
            .iter()
            .flat_map(|module| &module.items)
            .filter_map(|item| match item {
                Item::Impl(implementation) => Some(implementation),
                _ => None,
            })
            .flat_map(|implementation| &implementation.items)
            .find_map(|member| match member {
                ImplItem::Fn(method) if method.name.text == "first_word" => Some(method),
                _ => None,
            })
            .expect("fixture method");
        let definition = resolved.declared(method.name.span).unwrap();
        resolved.persistent_id(definition).unwrap()
    }

    let owner = |version| CrateIdentity::new("vendor_uart", version);
    let library = "module uart;
        pub struct Packet<N: integer> { pub data: [integer; N] }
        impl<N: integer> Packet<N> {
            pub fn first_word() -> integer { return self.data[0]; }
        }
        pub fn echo(x: Packet<3>) -> Packet<3> { return x; }";
    let original = compiler().compile(
        CompileRequest::new(
            SourceInput::memory("/library/src/lib.siox", library),
            Emit::Metadata,
        )
        .with_crate_identity(owner("v1")),
    );
    assert!(original.succeeded(), "{}", original.render_diagnostics());
    let portable = original
        .typed
        .as_ref()
        .unwrap()
        .persistent_type(
            returned_type(&original),
            original.resolved.as_ref().unwrap(),
        )
        .unwrap();

    let consume = |alias, version| {
        let source = format!(
            "module app; use {alias}::Packet;
            fn echo(x: Packet<3>) -> Packet<3> {{ return x; }}"
        );
        compiler().compile(
            request(&source)
                .with_module_sources([module(alias, library).with_crate_identity(owner(version))]),
        )
    };
    for alias in ["serial", "peripheral"] {
        let consumer = consume(alias, "v1");
        assert!(consumer.succeeded(), "{}", consumer.render_diagnostics());
        let typed = consumer.typed.as_ref().unwrap();
        let resolved = consumer.resolved.as_ref().unwrap();
        let context = TypeImportContext::new(typed, resolved).unwrap();
        assert_eq!(
            &context.restore(&portable).unwrap(),
            returned_type(&consumer)
        );
        assert_eq!(
            typed
                .persistent_type(returned_type(&consumer), resolved)
                .unwrap(),
            portable
        );
        assert_eq!(method_identity(&consumer), method_identity(&original));
    }
    let updated = consume("serial", "v2");
    assert!(updated.succeeded(), "{}", updated.render_diagnostics());
    let context = TypeImportContext::new(
        updated.typed.as_ref().unwrap(),
        updated.resolved.as_ref().unwrap(),
    )
    .unwrap();
    assert!(matches!(
        context.restore(&portable),
        Err(TypeImportError::MissingDefinition(_))
    ));
}
