#![cfg(feature = "cli")]

use siox::compiler::{FileArtifact, ToolchainInfo};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .args(args)
        .arg("--std")
        .arg("a-std-directory-that-does-not-exist")
        .output()
        .unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "query performed compiler work: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn version_queries_need_neither_source_nor_std() {
    let info = ToolchainInfo::current();
    for args in [&["--version"][..], &["-V"][..]] {
        assert_eq!(success(cli(args)), format!("sioxc {}\n", info.version));
    }
    let verbose = success(cli(&["-vV"]));
    assert!(verbose.starts_with(&format!("sioxc {}\n", info.version)));
    assert!(verbose.contains(&format!("release: {}\nhost: {}\n", info.version, info.host)));
    let (major, minor, patch) = info.llvm_version.unwrap();
    assert!(verbose.contains(&format!("LLVM version: {major}.{minor}.{patch}\n")));
}

#[test]
fn linker_environment_query_is_read_only_and_never_reports_values() {
    let names = ToolchainInfo::native_linker_environment();
    assert!(names.contains(&"LD_RUN_PATH"));
    assert_eq!(
        names
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        names.len()
    );
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .env_remove("PATH")
        .env("LD_RUN_PATH", "do-not-disclose-this-value")
        .args(["--print=linker-env", "--std", "missing-std"])
        .output()
        .unwrap();
    let text = success(output);
    assert_eq!(text, format!("{}\n", names.join("\n")));
    assert!(!text.contains("do-not-disclose-this-value"));
}

#[cfg(unix)]
#[test]
fn native_linker_query_and_build_share_effective_path_selection() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let actual = ToolchainInfo::native_linker().unwrap();
    let root = std::env::temp_dir().join(format!("siox-linker-query-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    for directory in ["blocked", "selected driver"] {
        std::fs::create_dir(root.join(directory)).unwrap();
    }
    let blocked = root.join("blocked/clang");
    std::fs::write(&blocked, "not executable").unwrap();
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o600)).unwrap();
    let selected = root.join("selected driver/clang");
    symlink(&actual, &selected).unwrap();
    let mut paths = vec![PathBuf::from("blocked"), PathBuf::from("selected driver")];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let path = std::env::join_paths(paths).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
    command.current_dir(&root).env("PATH", &path);
    assert_eq!(
        success(
            command
                .args(["--print=linker", "--std", "missing-std"])
                .output()
                .unwrap()
        ),
        format!("{}\n", selected.display())
    );
    let source = root.join("smoke.siox");
    std::fs::write(
        &source,
        "module smoke; #[test] entity Smoke {} impl Smoke { process { assert!(1 + 1 == 2); } }",
    )
    .unwrap();
    let executable = root.join("smoke.test");
    assert!(!executable.exists(), "a query must not compile a design");
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .current_dir(&root)
        .env("PATH", &path)
        .arg(&source)
        .args([
            "--test",
            "--std",
            concat!(env!("CARGO_MANIFEST_DIR"), "/std"),
            "--out",
        ])
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(Command::new(&executable)
        .arg("-o")
        .arg(root.join("smoke.vcd"))
        .status()
        .unwrap()
        .success());
    for name in [std::ffi::OsString::from("line\nbreak"), {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(b"invalid-\xff".to_vec())
    }] {
        let directory = root.join(name);
        std::fs::create_dir(&directory).unwrap();
        symlink(&actual, directory.join("clang")).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
            .env("PATH", directory)
            .arg("--print=cfg,linker")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("line-based query"));
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_native_linker_fails_queries_without_partial_output() {
    for path in [None, Some("")] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
        command.args(["--print=cfg,linker", "--std", "missing-std"]);
        match path {
            Some(path) => {
                command.env("PATH", path);
            }
            None => {
                command.env_remove("PATH");
            }
        }
        let output = command.output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty(), "failed queries must be atomic");
        assert!(String::from_utf8_lossy(&output.stderr).contains("native linker"));
    }
}

#[test]
fn print_queries_return_actual_targets_and_shared_filenames_without_io() {
    let target = ToolchainInfo::current().native_target.unwrap();
    let cfg = ToolchainInfo::current().host_cfg.join("\n");
    assert_eq!(success(cli(&["--print", "cfg"])), format!("{cfg}\n"));
    // `--cfg` options are reported with the host facts, as rustc does.
    let with_feature = success(cli(&["--print", "cfg", "--cfg", "feature=\"fast\""]));
    assert!(with_feature.lines().any(|line| line == "feature=\"fast\""));
    assert_eq!(with_feature.lines().count(), cfg.lines().count() + 1);
    assert_eq!(
        success(cli(&["--print", "target-triple"])),
        format!("{target}\n")
    );
    assert_eq!(
        success(cli(&["--print=file-names", "missing/source.siox"])),
        "source.o\n"
    );
    assert_eq!(
        success(cli(&[
            "missing/source.siox",
            "--test",
            "--print",
            "file-names"
        ])),
        "source.test\n"
    );
    assert_eq!(
        success(cli(&[
            "missing/source.siox",
            "--print=file-names",
            "-o",
            "missing/explicit.name"
        ])),
        "explicit.name\n"
    );
    assert_eq!(
        success(cli(&[
            "--print=target-triple,file-names",
            "missing/source.siox"
        ])),
        format!("{target}\nsource.o\n")
    );
    assert!(!PathBuf::from("missing/explicit.name").exists());
    let output = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .env_remove("PATH")
        .args([
            "--print=target-triple,file-names",
            "missing/source.siox",
            "--std",
            "missing-std",
        ])
        .output()
        .unwrap();
    assert_eq!(success(output), format!("{target}\nsource.o\n"));
}

#[test]
fn invalid_queries_and_missing_compile_inputs_fail_without_partial_output() {
    for args in [
        vec![],
        vec!["--print", "not-a-query"],
        vec!["--print=file-names"],
        vec!["--print=target-triple,file-names"],
        vec!["bad\nname.siox", "--print=file-names"],
        vec!["missing.siox", "--print=file-names", "--emit", "ir"],
        vec![
            "missing.siox",
            "--test",
            "--emit",
            "metadata",
            "--print=target-triple",
        ],
    ] {
        let output = cli(&args);
        assert!(!output.status.success(), "{args:?}");
        assert!(
            output.stdout.is_empty(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("error"),
            "{args:?}"
        );
    }
}

#[test]
fn queried_default_names_match_actual_native_artifacts() {
    let root = std::env::temp_dir().join(format!("siox-toolchain-query-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let file = root.join("smoke.siox");
    std::fs::write(&file, "module smoke;\nentity Dut { result: integer out }\nimpl Dut { result = 7; }\n#[test] entity Smoke {}\nimpl Smoke { process { assert!(1 + 1 == 2); } }\n").unwrap();
    for (kind, test) in [
        (FileArtifact::Object, false),
        (FileArtifact::TestExecutable, true),
    ] {
        let mut query = Command::new(env!("CARGO_BIN_EXE_sioxc"));
        query.arg(&file).arg("--print=file-names");
        if test {
            query.arg("--test");
        }
        let filename = success(query.output().unwrap());
        let path = kind.default_path(&file);
        assert_eq!(path.file_name().unwrap().to_str().unwrap(), filename.trim());
        assert!(!path.exists(), "query created an artifact");
        let mut build = Command::new(env!("CARGO_BIN_EXE_sioxc"));
        build
            .arg(&file)
            .arg("--std")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/std"));
        if test {
            build.arg("--test");
        } else {
            build.args(["--top", "Dut"]);
        }
        let output = build.output().unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(std::fs::metadata(&path).unwrap().len() > 0);
        if test {
            let vcd = root.join("smoke.vcd");
            let output = Command::new(&path).arg("-o").arg(&vcd).output().unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(std::fs::read_to_string(vcd)
                .unwrap()
                .contains("$enddefinitions"));
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_check_writes_its_metadata_artifact_only_when_asked_and_only_on_success() {
    // `--emit metadata --out` is `wafer check`'s artifact, like rustc's `.rmeta`.
    let root = std::env::temp_dir().join(format!("siox-check-artifact-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir(&root).unwrap();
    let file = root.join("lib.siox");
    let check = |source: &str, out: Option<&Path>| {
        std::fs::write(&file, source).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_sioxc"));
        command
            .arg(&file)
            .args(["--emit", "metadata", "--std"])
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/std"));
        if let Some(out) = out {
            command.arg("--out").arg(out);
        }
        command.output().unwrap()
    };
    let queried = Command::new(env!("CARGO_BIN_EXE_sioxc"))
        .arg(&file)
        .args(["--emit", "metadata", "--print=file-names"])
        .output()
        .unwrap();
    assert_eq!(success(queried).trim(), "lib.smeta");
    let out = root.join("lib.smeta");
    assert!(
        check("module lib; pub fn one() -> integer { return 1; }\n", None)
            .status
            .success()
    );
    assert!(!out.exists(), "a plain check writes nothing");
    assert!(check(
        "module lib; pub fn one() -> integer { return 1; }\n",
        Some(&out)
    )
    .status
    .success());
    assert!(std::fs::metadata(&out).unwrap().len() > 0);
    std::fs::remove_file(&out).unwrap();
    assert!(!check(
        "module lib; pub fn one() -> integer { return true; }\n",
        Some(&out)
    )
    .status
    .success());
    assert!(!out.exists(), "a failed check writes no artifact");
    let _ = std::fs::remove_dir_all(&root);
}
