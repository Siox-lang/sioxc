use siox::compiler::{CompileRequest, Compiler, Emit, FailureKind, SourceInput};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "siox-deps-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn input(&self) -> PathBuf {
        let path = self.0.join("input.siox");
        std::fs::write(
            &path,
            "module input; entity Dut { value: integer out } impl Dut { value = 7; }\n",
        )
        .unwrap();
        path
    }

    fn compiler(&self) -> Compiler {
        Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
    }

    fn request(&self, source: &Path, emit: Emit) -> CompileRequest {
        CompileRequest::new(SourceInput::path(source), emit)
            .with_dependency_info(self.0.join("unit.d"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn succeeded(compilation: &siox::compiler::Compilation) {
    assert!(
        compilation.succeeded(),
        "{}{:?}",
        compilation.render_diagnostics(),
        compilation.failure
    );
}

#[cfg(all(feature = "llvm", target_os = "linux"))]
#[test]
fn native_sidecar_records_actual_link_reads_without_temporary_objects() {
    let fixture = Fixture::new();
    let source = fixture.0.join("test.siox");
    std::fs::write(
        &source,
        "module smoke; #[test] entity Smoke {} impl Smoke { process { assert!(1 + 1 == 2); } }\n",
    )
    .unwrap();
    let output = fixture.0.join("native #cash$space.test");
    let compilation = fixture.compiler().compile(
        fixture
            .request(&source, Emit::TestExecutable)
            .with_output(&output),
    );
    succeeded(&compilation);
    assert!(!compilation.native_link_inputs.is_empty());
    assert!(compilation
        .native_link_inputs
        .iter()
        .all(|path| path.is_absolute() && path.is_file()));
    let sidecar = std::fs::read_to_string(fixture.0.join("unit.d")).unwrap();
    assert_eq!(
        sidecar
            .lines()
            .filter(|line| line.starts_with("# link-input: "))
            .count(),
        compilation.native_link_inputs.len()
    );
    assert!(!sidecar.contains("siox_process_runtime_"));
    assert!(std::process::Command::new(&output)
        .arg("-o")
        .arg(fixture.0.join("native.vcd"))
        .status()
        .unwrap()
        .success());
    assert!(std::fs::read_to_string(fixture.0.join("native.vcd"))
        .unwrap()
        .contains("$enddefinitions"));
}

#[test]
fn metadata_sidecar_tracks_exact_loaded_inputs_and_replaces_previous_output() {
    let fixture = Fixture::new();
    let source = fixture.input();
    let output = fixture.0.join("unit.d");
    std::fs::write(&output, "previous depfile").unwrap();
    let compilation = fixture
        .compiler()
        .compile(fixture.request(&source, Emit::Metadata));
    succeeded(&compilation);
    assert!(compilation.artifact.is_none());
    assert_eq!(compilation.dependency_info.as_ref(), Some(&output));
    let text = std::fs::read_to_string(&output).unwrap();
    assert!(text.split_once(": ").unwrap().0.ends_with("unit.d"));
    assert!(text.contains("input.siox"));
    assert!(compilation.sources.iter().len() > 1);
    for file in compilation.sources.iter() {
        if let Some(path) = &file.path {
            assert!(
                text.contains(path.file_name().unwrap().to_str().unwrap()),
                "missing {}",
                path.display()
            );
        } else {
            assert!(
                !text.contains(&file.name),
                "embedded source leaked into depfile"
            );
        }
    }
    assert!(!text.contains("<core>"));
    assert_eq!(text.lines().count(), 1);
    assert!(text.ends_with('\n'));
    let second = fixture
        .compiler()
        .compile(fixture.request(&source, Emit::Metadata));
    succeeded(&second);
    assert_eq!(std::fs::read_to_string(&output).unwrap(), text);
    assert!(!fixture.0.join("input.o").exists());
    assert!(std::fs::read_dir(&fixture.0).unwrap().all(|entry| !entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".siox-dep-")));
}

#[test]
fn failed_analysis_and_incomplete_or_memory_requests_preserve_existing_sidecars() {
    let fixture = Fixture::new();
    let source = fixture.input();
    let output = fixture.0.join("unit.d");
    std::fs::write(&output, "previous depfile").unwrap();
    for emit in [Emit::Tokens, Emit::Source, Emit::Expanded] {
        let compilation = fixture.compiler().compile(fixture.request(&source, emit));
        assert_eq!(compilation.failure.unwrap().kind, FailureKind::Output);
        assert!(compilation.dependency_info.is_none());
        assert_eq!(
            std::fs::read_to_string(&output).unwrap(),
            "previous depfile"
        );
    }
    let memory = CompileRequest::new(
        SourceInput::memory(&source, "module input;"),
        Emit::Metadata,
    )
    .with_dependency_info(&output);
    assert_eq!(
        fixture.compiler().compile(memory).failure.unwrap().kind,
        FailureKind::Output
    );
    std::fs::write(&source, "module input; entity Bad { value: Missing in }\n").unwrap();
    let compilation = fixture
        .compiler()
        .compile(fixture.request(&source, Emit::Metadata));
    assert!(!compilation.succeeded());
    assert!(compilation.dependency_info.is_none());
    assert_eq!(
        std::fs::read_to_string(&output).unwrap(),
        "previous depfile"
    );
}

#[test]
fn entry_and_artifact_collisions_fail_before_compilation_or_writes() {
    let fixture = Fixture::new();
    let source = fixture.input();
    let original = std::fs::read(&source).unwrap();
    let artifact = fixture.0.join("design.o");
    std::fs::write(&artifact, "previous artifact").unwrap();
    for output in [&source, &artifact] {
        let request = CompileRequest::new(SourceInput::path(&source), Emit::object())
            .with_output(&artifact)
            .with_dependency_info(output);
        let compilation = fixture.compiler().compile(request);
        assert_eq!(compilation.failure.unwrap().kind, FailureKind::Output);
        assert!(compilation.sources.iter().next().is_none());
        assert_eq!(std::fs::read(&source).unwrap(), original);
        assert_eq!(
            std::fs::read_to_string(&artifact).unwrap(),
            "previous artifact"
        );
    }
}

#[test]
fn output_io_errors_do_not_leave_partial_depfiles() {
    let fixture = Fixture::new();
    let source = fixture.input();
    let directory = fixture.0.join("unit.d");
    std::fs::create_dir(&directory).unwrap();
    let compilation = fixture
        .compiler()
        .compile(fixture.request(&source, Emit::Metadata));
    assert_eq!(compilation.failure.unwrap().kind, FailureKind::Output);
    assert!(compilation.dependency_info.is_none());
    assert!(directory.is_dir());
    assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn disk_paths_are_not_filtered_by_embedded_source_display_markers() {
    let fixture = Fixture::new();
    let directory = fixture.0.join("<core>");
    std::fs::create_dir(&directory).unwrap();
    let source = directory.join("attrs.siox");
    std::fs::rename(fixture.input(), &source).unwrap();
    let compilation = fixture
        .compiler()
        .compile(fixture.request(&source, Emit::Metadata));
    succeeded(&compilation);
    let text = std::fs::read_to_string(fixture.0.join("unit.d")).unwrap();
    assert!(text.contains(source.to_str().unwrap()));
    assert!(compilation.sources.iter().any(|file| file.path.is_none()));
}

#[test]
fn loaded_standard_library_sources_cannot_be_overwritten_by_a_sidecar() {
    let fixture = Fixture::new();
    let source = fixture.input();
    let original = fixture.compiler().compile(CompileRequest::new(
        SourceInput::path(&source),
        Emit::Metadata,
    ));
    succeeded(&original);
    let std_root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"));
    let mirror = fixture.0.join("std");
    let mut destination = None;
    // Mirror only the actual loaded std files so the negative test cannot damage the checkout.
    for file in original.sources.iter() {
        let Some(relative) = file
            .path
            .as_ref()
            .and_then(|path| path.strip_prefix(std_root).ok())
        else {
            continue;
        };
        let path = mirror.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &file.text).unwrap();
        destination = Some(path);
    }
    let destination = destination.expect("no std input was loaded");
    let saved = std::fs::read(&destination).unwrap();
    let result = Compiler::new(&mirror).compile(
        CompileRequest::new(SourceInput::path(source), Emit::Metadata)
            .with_dependency_info(&destination),
    );
    assert!(result.typed.is_some(), "{}", result.render_diagnostics());
    assert_eq!(result.failure.unwrap().kind, FailureKind::Output);
    assert!(result.dependency_info.is_none());
    assert_eq!(std::fs::read(&destination).unwrap(), saved);
}

#[cfg(unix)]
#[test]
fn symlinks_cannot_hide_source_output_collisions() {
    let fixture = Fixture::new();
    let source = fixture.input();
    let saved = std::fs::read(&source).unwrap();
    let alias = fixture.0.join("alias.d");
    std::os::unix::fs::symlink(&source, &alias).unwrap();
    let result = fixture.compiler().compile(
        CompileRequest::new(SourceInput::path(&source), Emit::Metadata).with_dependency_info(alias),
    );
    assert_eq!(result.failure.unwrap().kind, FailureKind::Output);
    assert!(result.sources.iter().next().is_none());
    assert_eq!(std::fs::read(&source).unwrap(), saved);
}

#[cfg(unix)]
#[test]
fn source_hardlinks_are_not_modified_by_atomic_depfile_replacement() {
    let fixture = Fixture::new();
    let source = fixture.input();
    let original = std::fs::read(&source).unwrap();
    std::fs::hard_link(&source, fixture.0.join("unit.d")).unwrap();
    let compilation = fixture
        .compiler()
        .compile(fixture.request(&source, Emit::Metadata));
    succeeded(&compilation);
    assert_eq!(std::fs::read(&source).unwrap(), original);
}

#[cfg(all(unix, feature = "llvm"))]
#[test]
#[ignore = "requires actual GNU Make"]
fn actual_make_accepts_special_character_dependency_paths() {
    let fixture = Fixture::new();
    for name in [
        "space #cash$colon:slash\\",
        "glob[ab]*?",
        "percent%",
        "pipe|",
        "semi;",
        "glob[ab]*?percent%pipe|semi;",
        "quoted\\;semi",
        "back\\ space and(paren)",
    ] {
        let source = fixture.0.join(format!("{name}.siox"));
        std::fs::rename(fixture.input(), &source).unwrap();
        let output = fixture.0.join(format!("{name}.d"));
        let mixed = name.contains('%') && name.contains('[');
        let native = fixture.0.join(if mixed {
            "mixed-native.o".into()
        } else {
            format!("{name}.o")
        });
        let request = CompileRequest::new(SourceInput::path(&source), Emit::object())
            .with_output(&native)
            .with_dependency_info(&output);
        succeeded(&fixture.compiler().compile(request));
        if name.contains("glob") {
            let trap_name = name.replace("glob[ab]*?", "globaZZ");
            let trap_source = fixture.0.join(format!("{trap_name}.siox"));
            std::fs::write(&trap_source, std::fs::read(&source).unwrap()).unwrap();
            let trap = fixture.0.join(format!("{trap_name}.o"));
            succeeded(&fixture.compiler().compile(
                CompileRequest::new(SourceInput::path(&source), Emit::object()).with_output(trap),
            ));
        }
        // Consumers supply the recipe; the compiler depfile deliberately has none.
        let rule = std::fs::read_to_string(&output).unwrap();
        let target = rule.split_once(": ").unwrap().0;
        let recipe = fixture.0.join("recipe.mk");
        std::fs::write(&recipe, format!("{target}:\n\t@:\n")).unwrap();
        let make = std::process::Command::new("make")
            .arg("-n")
            .arg("-f")
            .arg(&output)
            .arg("-f")
            .arg(&recipe)
            .arg(&native)
            .current_dir(&fixture.0)
            .output()
            .unwrap();
        assert!(
            make.status.success(),
            "{name}: depfile={rule:?}\n{}{}",
            String::from_utf8_lossy(&make.stdout),
            String::from_utf8_lossy(&make.stderr)
        );
        let time = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
        std::fs::File::open(&native)
            .unwrap()
            .set_modified(time)
            .unwrap();
        std::fs::File::open(&source)
            .unwrap()
            .set_modified(time + std::time::Duration::from_secs(3600))
            .unwrap();
        let stale = std::process::Command::new("make")
            .arg("-q")
            .arg("--debug=v")
            .arg("-f")
            .arg(&output)
            .arg("-f")
            .arg(&recipe)
            .arg(&native)
            .current_dir(&fixture.0)
            .output()
            .unwrap();
        assert_eq!(
            stale.status.code(),
            Some(1),
            "{name}: depfile={rule:?}\n{}{}",
            String::from_utf8_lossy(&stale.stdout),
            String::from_utf8_lossy(&stale.stderr)
        );
    }
}

#[cfg(unix)]
#[test]
fn unrepresentable_make_targets_fail_without_overwriting_existing_outputs() {
    let fixture = Fixture::new();
    let source = fixture.input();
    for name in ["equals=target.o", "wildcard*percent%.o"] {
        let target = fixture.0.join(name);
        std::fs::write(&target, "previous output").unwrap();
        std::fs::write(fixture.0.join("unit.d"), "previous depfile").unwrap();
        let compilation = fixture.compiler().compile(
            fixture
                .request(&source, Emit::object())
                .with_output(&target),
        );
        assert_eq!(compilation.failure.unwrap().kind, FailureKind::Output);
        assert!(compilation.sources.iter().next().is_none());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "previous output");
        assert_eq!(
            std::fs::read_to_string(fixture.0.join("unit.d")).unwrap(),
            "previous depfile"
        );
    }
}

#[cfg(unix)]
#[test]
fn unrepresentable_source_paths_fail_before_native_compilation() {
    let fixture = Fixture::new();
    for name in ["tab\tinput.siox", "equals=input.siox"] {
        let source = fixture.0.join(name);
        std::fs::write(&source, std::fs::read(fixture.input()).unwrap()).unwrap();
        let native = fixture.0.join("unwritten.o");
        let result = fixture.compiler().compile(
            fixture
                .request(&source, Emit::object())
                .with_output(&native),
        );
        assert_eq!(result.failure.unwrap().kind, FailureKind::Output);
        assert!(result.sources.iter().next().is_none());
        assert!(!native.exists());
    }
}

#[cfg(feature = "cli")]
#[test]
fn cli_native_artifacts_and_dependency_sidecars_share_one_compilation() {
    let fixture = Fixture::new();
    let source = fixture.0.join("smoke.siox");
    std::fs::write(&source, "module smoke; entity Dut { value: integer out } impl Dut { value = 7; } #[test] entity Smoke {} impl Smoke { process { assert!(1 + 1 == 2); } }\n").unwrap();
    for test in [false, true] {
        let native = fixture
            .0
            .join(if test { "native.test" } else { "native.o" });
        let depfile = fixture
            .0
            .join(if test { "native.test.d" } else { "native.o.d" });
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_sioxc"));
        command
            .arg(&source)
            .arg("--out")
            .arg(&native)
            .arg("--dep-info")
            .arg(&depfile)
            .arg("--std")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/std"));
        if test {
            command.arg("--test");
        } else {
            command.args(["--top", "Dut"]);
        }
        let compiled = command.output().unwrap();
        assert!(
            compiled.status.success(),
            "{}{}",
            String::from_utf8_lossy(&compiled.stdout),
            String::from_utf8_lossy(&compiled.stderr)
        );
        assert!(std::fs::metadata(&native).unwrap().len() > 0);
        assert!(std::fs::read_to_string(&depfile)
            .unwrap()
            .split_once(": ")
            .unwrap()
            .0
            .ends_with(native.file_name().unwrap().to_str().unwrap()));
        if test {
            let ran = std::process::Command::new(&native)
                .current_dir(&fixture.0)
                .output()
                .unwrap();
            assert!(
                ran.status.success(),
                "{}{}",
                String::from_utf8_lossy(&ran.stdout),
                String::from_utf8_lossy(&ran.stderr)
            );
        }
    }
    let untouched = fixture.0.join("query.d");
    let queried = std::process::Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .arg("missing.siox")
        .arg("--print=file-names")
        .arg("--dep-info")
        .arg(&untouched)
        .arg("--std")
        .arg("missing-std")
        .output()
        .unwrap();
    assert!(queried.status.success());
    assert_eq!(queried.stdout, b"missing.o\n");
    assert!(!untouched.exists());
}
