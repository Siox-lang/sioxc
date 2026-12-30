use siox::compiler::{Artifact, CompileRequest, Compiler, Emit, ModuleSource, SourceInput};
use std::path::PathBuf;

const SOURCE: &str = "module app; use dependency::value; #[test] entity Smoke {} impl Smoke { process { assert!(value() == 42, \"own smoke\"); } } entity Untested {}";
const DEPENDENCY: &str = "module dependency; pub fn value() -> integer { return 42; } #[test] entity DependencyTest {} impl DependencyTest { process { assert!(false, \"dependency must not run\"); } }";

fn request(emit: Emit) -> CompileRequest {
    CompileRequest::new(SourceInput::memory("/project/app.siox", SOURCE), emit).with_module_sources(
        [ModuleSource::new(
            "dependency",
            SourceInput::memory("/dependencies/lib.siox", DEPENDENCY),
        )],
    )
}

fn compiler() -> Compiler {
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
}

#[test]
fn canonical_test_plan_is_available_without_codegen_and_obeys_source_ownership() {
    let unfiltered = compiler().compile(request(Emit::TestPlan));
    assert!(
        unfiltered.succeeded(),
        "{} {:?}",
        unfiltered.render_diagnostics(),
        unfiltered.failure
    );
    // A dependency's tests are not the dependent's, as with Cargo: without a
    // selection only the entry's own test is a root.
    assert_eq!(
        unfiltered.artifact,
        Some(Artifact::Text("app::Smoke\n".into()))
    );
    assert!(unfiltered.design.is_none());
    let dependency = compiler().compile(
        request(Emit::TestPlan).with_test_sources([PathBuf::from("/dependencies/lib.siox")]),
    );
    assert_eq!(
        dependency.artifact,
        Some(Artifact::Text("dependency::DependencyTest\n".into()))
    );
    let filtered = compiler()
        .compile(request(Emit::TestPlan).with_test_sources([PathBuf::from("/project/app.siox")]));
    assert!(
        filtered.succeeded(),
        "{} {:?}",
        filtered.render_diagnostics(),
        filtered.failure
    );
    assert_eq!(
        filtered.artifact,
        Some(Artifact::Text("app::Smoke\n".into()))
    );
    assert_eq!(filtered.test_plan.unwrap().len(), 1);
}

#[test]
fn libraries_without_tests_have_an_empty_successful_plan() {
    let compilation = compiler().compile(CompileRequest::new(
        SourceInput::memory(
            "/project/lib.siox",
            "module library; pub fn value() -> integer { return 42; }",
        ),
        Emit::TestPlan,
    ));
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    assert_eq!(compilation.artifact, Some(Artifact::Text(String::new())));
    assert!(compilation.test_plan.unwrap().is_empty());
}

#[cfg(feature = "llvm")]
#[test]
fn selected_native_compilation_excludes_dependency_tests() {
    let binary = std::env::temp_dir().join(format!("siox_selected_tests_{}", std::process::id()));
    let compilation = compiler().compile(
        request(Emit::TestExecutable)
            .with_test_sources([PathBuf::from("/project/app.siox")])
            .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("DependencyTest"));
    std::fs::remove_file(binary).unwrap();
}

#[cfg(feature = "llvm")]
#[test]
fn a_crate_without_tests_builds_a_harness_that_runs_none() {
    // As rustc's `--test`: a package tool tests every target, and a target
    // without tests reports zero rather than failing to build.
    let binary = std::env::temp_dir().join(format!("siox_no_tests_{}", std::process::id()));
    let compilation = compiler().compile(
        CompileRequest::new(
            SourceInput::memory(
                "/project/lib.siox",
                "module library; pub fn value() -> integer { return 42; }",
            ),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{} {:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
    let output = std::process::Command::new(&binary).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("running 0 tests"), "{stdout}");
    let _ = std::fs::remove_file(&binary);
}

#[cfg(feature = "llvm")]
#[test]
fn a_library_object_needs_no_single_top() {
    // `--crate-type lib`: functions only (no entity), or several roots.
    for source in [
        "module library; pub fn value() -> integer { return 42; }",
        "module library; entity A { y: integer out } impl A { y = 1; } \
         entity B { y: integer out } impl B { y = 2; }",
        // A generic entity is instantiated by its users (#898).
        "module library; use std::bits::unsigned; \
         pub entity Counter<W: integer> { q: unsigned<W> out } impl<W: integer> Counter<W> { q = 0; }",
    ] {
        let object = std::env::temp_dir().join(format!("siox_library_{}.o", std::process::id()));
        let request = |library| {
            CompileRequest::new(
                SourceInput::memory("/project/lib.siox", source),
                Emit::Object { top: None },
            )
            .with_output(&object)
            .with_library(library)
        };
        assert!(!compiler().compile(request(false)).succeeded(), "{source}");
        let compilation = compiler().compile(request(true));
        assert!(
            compilation.succeeded(),
            "{source}: {} {:?}",
            compilation.render_diagnostics(),
            compilation.failure
        );
        assert!(std::fs::metadata(&object).unwrap().len() > 0);
        let _ = std::fs::remove_file(&object);
    }
}

#[test]
fn a_design_of_only_generic_entities_says_it_needs_a_concrete_root() {
    let compilation = compiler().compile(CompileRequest::new(
        SourceInput::memory(
            "/project/lib.siox",
            "module library; use std::bits::unsigned; \
             pub entity Counter<W: integer> { q: unsigned<W> out } impl<W: integer> Counter<W> { q = 0; }",
        ),
        Emit::Object { top: None },
    ));
    let failure = compilation.failure.expect("no single top").to_string();
    assert!(
        failure.contains("every entity is generic (library::Counter)"),
        "{failure}"
    );
    // A check analyses the generic body without elaborating it.
    let check = compiler().compile(CompileRequest::new(
        SourceInput::memory(
            "/project/lib.siox",
            "module library; use std::bits::unsigned; \
             pub entity Counter<W: integer> { q: unsigned<W> out } impl<W: integer> Counter<W> { q = 0; }",
        ),
        Emit::Metadata,
    ));
    assert!(check.succeeded(), "{}", check.render_diagnostics());
}
