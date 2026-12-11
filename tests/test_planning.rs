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
