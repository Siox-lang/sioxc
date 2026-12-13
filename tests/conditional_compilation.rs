//! `#[cfg(..)]`, `cfg!(..)` and `--cfg`, exactly as rustc (2026-12-11 ruling).

use siox::compiler::{Artifact, CompileRequest, Compiler, Emit, FailureKind, SourceInput};

fn compile(source: &str, emit: Emit, cfg: &[&str]) -> siox::compiler::Compilation {
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(SourceInput::memory("/project/app.siox", source), emit)
            .with_cfg(cfg.iter().map(|option| option.to_string())),
    )
}

fn plan(source: &str, cfg: &[&str]) -> String {
    let compilation = compile(source, Emit::TestPlan, cfg);
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    match compilation.artifact {
        Some(Artifact::Text(text)) => text,
        other => panic!("{other:?}"),
    }
}

const FEATURES: &str = r#"module app;
#[cfg(feature = "fast")]
fn speed() -> integer { return 2; }
#[cfg(not(feature = "fast"))]
fn speed() -> integer { return 1; }
#[test] entity Base {}
impl Base { process { assert!(speed() > 0, "speed"); } }
#[cfg(all(feature = "fast", any(feature = "wide", unix)))]
#[test] entity Fast {}
impl Fast { process { assert!(speed() == 2, "fast"); } }
"#;

#[test]
fn a_false_cfg_removes_an_item_before_it_is_resolved() {
    // The two `speed` definitions never coexist, and `Fast` (entity and
    // impl) exists only with both features.
    let fast_impl = FEATURES.replace(
        "impl Fast {",
        "#[cfg(all(feature = \"fast\", any(feature = \"wide\", unix)))]\nimpl Fast {",
    );
    assert_eq!(plan(&fast_impl, &[]), "app::Base\n");
    assert_eq!(
        plan(&fast_impl, &["feature=\"fast\"", "feature=\"wide\""]),
        "app::Base\napp::Fast\n"
    );
}

#[test]
fn removed_code_must_parse_but_is_never_checked() {
    let source = r#"module app;
#[cfg(any())]
fn broken() -> integer { return nowhere(); }
#[test] entity Uses {}
impl Uses {
    #[cfg(feature = "probe")]
    let probe: Bit = missing_value;
    process {
        #[cfg(feature = "probe")]
        undefined = 1;
        assert!(true, "kept");
    }
}
"#;
    assert_eq!(plan(source, &[]), "app::Uses\n");
    let enabled = compile(source, Emit::TestPlan, &["feature=\"probe\""]);
    assert!(!enabled.succeeded(), "the enabled member must be checked");
    let unparsable = compile(
        "module app; #[cfg(any())] fn broken( -> integer {}",
        Emit::Metadata,
        &[],
    );
    assert!(unparsable.diagnostics.has_errors());
}

#[test]
fn cfg_macro_is_the_predicate_as_bool_and_host_facts_are_set() {
    let source = format!(
        "module app; fn f() -> Bool {{ return cfg!(feature = \"fast\") or cfg!(not(target_arch = {:?})); }}",
        std::env::consts::ARCH
    );
    let expanded = |cfg: &[&str]| match compile(&source, Emit::Expanded, cfg).artifact {
        Some(Artifact::Text(text)) => text,
        other => panic!("{other:?}"),
    };
    assert!(
        expanded(&[]).contains("core::primitive::Bool::false or core::primitive::Bool::false"),
        "{}",
        expanded(&[])
    );
    assert!(expanded(&["feature=\"fast\""])
        .contains("core::primitive::Bool::true or core::primitive::Bool::false"));
}

#[test]
fn invalid_cfg_options_are_input_failures() {
    let compilation = compile("module app;", Emit::Metadata, &["feature=fast"]);
    assert_eq!(
        compilation.failure.map(|failure| failure.kind),
        Some(FailureKind::Input)
    );
}

#[test]
fn each_crate_is_compiled_under_its_own_options() {
    use siox::compiler::ModuleSource;
    // `width` type-checks only with `wide` set *for the dependency*: the
    // entry's `--cfg` does not reach it, its own `--module-cfg` does.
    let dependency = r#"module vendor;
#[cfg(feature = "wide")]
pub fn width() -> integer { return 16; }
#[cfg(not(feature = "wide"))]
pub fn width() -> integer { return nowhere(); }
"#;
    let compile_with = |entry_cfg: &[&str], dependency_cfg: &[&str]| {
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory(
                    "/project/app.siox",
                    "module app; use vendor::width; fn w() -> integer { return width(); }",
                ),
                Emit::Metadata,
            )
            .with_cfg(entry_cfg.iter().map(|option| option.to_string()))
            .with_module_sources([ModuleSource::new(
                "vendor",
                SourceInput::memory("/vendor/lib.siox", dependency),
            )
            .with_cfg(dependency_cfg.iter().map(|option| option.to_string()))]),
        )
    };
    assert!(compile_with(&[], &["feature=\"wide\""]).succeeded());
    assert!(!compile_with(&["feature=\"wide\""], &[]).succeeded());
}

#[test]
fn test_is_set_only_when_building_tests() {
    let source = "module app; #[cfg(test)] fn helper() -> integer { return nowhere(); }";
    assert!(compile(source, Emit::Metadata, &[]).succeeded());
    assert!(!compile(source, Emit::TestPlan, &[]).succeeded());
}

#[test]
fn false_cfg_covers_grouped_lets_associated_types_stacks_and_shadowed_bool() {
    // #892: every binding of a grouped `let`, an associated type, stacked
    // false attributes, and `cfg!` despite a local `Bool`.
    let source = [
        "module m;",
        "enum Bool { nope }",
        "trait HasOut { type Out; }",
        "struct S {}",
        "impl HasOut for S {",
        "    #[cfg(test)] type Out = integer;",
        "    #[cfg(not(test))] type Out = Bool;",
        "}",
        "#[test] entity T {}",
        "impl T {",
        "    #[cfg(never_enabled)] let a, b: NonexistentType;",
        "    #[cfg(never_enabled)] #[cfg(also_never)] let c: NonexistentType;",
        "    process { assert!(cfg!(test), \"test\"); }",
        "}",
    ]
    .join("\n");
    assert_eq!(plan(&source, &[]), "m::T\n");
}
