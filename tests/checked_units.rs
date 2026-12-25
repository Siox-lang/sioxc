//! Building in units gives what checking a whole program at once gives: messages,
//! hierarchy, IR and LLVM text. `core` and `std` are checked first, or read as an
//! earlier build stored them, or a program is compiled as a library, and its tests
//! are run from another program.
//!
//! `SIOX_LIBRARY_CORPUS=DIR` compares every program below a directory, on request.
#![cfg(feature = "llvm")]

use std::path::{Path, PathBuf};

use siox::compiler::{
    Artifact, Compilation, CompileRequest, Compiler, Emit, Extern, ModuleSource, SourceInput,
};

fn compiler() -> Compiler {
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
}

fn compile(input: SourceInput, separate: bool) -> Compilation {
    let request = CompileRequest::new(input, Emit::LlvmIr)
        .with_tests(true)
        .with_separate_units(separate);
    compiler().compile(request)
}

/// The tests of the program at `path` in a program that only imports it: from its
/// source, and compiled to `file`. `None` if it does not compile as a library.
fn as_library(path: &Path, file: &Path) -> Option<[Compilation; 2]> {
    let test = || ["test".to_string()];
    let library = compiler().compile(
        CompileRequest::new(SourceInput::path(path), Emit::Metadata)
            .with_cfg(test())
            .with_output(file),
    );
    if !library.succeeded() {
        return None;
    }
    let segments = &library.modules[0].path.segments;
    let names: Vec<_> = segments.iter().map(|name| name.text.as_str()).collect();
    let name = names.join("::");
    let program = path.with_file_name("zz_importer.siox");
    let request = || {
        let source = format!("module zz_importer; use {name}::*;");
        CompileRequest::new(SourceInput::memory(&program, source), Emit::LlvmIr)
            .with_tests(true)
            .with_test_sources([path.to_path_buf()])
    };
    let source = ModuleSource::new(&name, SourceInput::path(path)).with_cfg(test());
    let compiled = Extern {
        name: name.clone(),
        path: file.to_path_buf(),
    };
    Some([
        compiler().compile(request().with_module_sources([source])),
        compiler().compile(request().with_libraries([compiled], [])),
    ])
}

/// What a compilation says and makes. Files, definitions and expansions are
/// numbered in another order, and some things listed so: those numbers and the order
/// of lines are left out. LLVM text names a file by an `i32` among others.
fn output(compilation: &Compilation) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    let mut add = |text: &str, session: &[&str]| {
        for line in text.lines() {
            let mut line = line.to_string();
            for prefix in session {
                let mut parts = line.split(prefix);
                let first = parts.next().unwrap_or_default().to_string();
                line = parts.fold(first, |line, part| {
                    line + prefix + part.trim_start_matches(|c: char| c.is_ascii_digit())
                });
            }
            lines.push(line);
        }
    };
    if let Some(Artifact::Text(text)) = &compilation.artifact {
        let text = text
            .lines()
            .filter(|line| !line.starts_with("@sx_source_location_files"));
        add(&text.collect::<Vec<_>>().join("\n"), &["i32 "]);
    }
    if let Some(design) = &compilation.design {
        let session = ["DefId(", "FileId(", "expansion: "];
        add(&design.to_ir_string(), &session);
    }
    lines.sort();
    let failure = compilation
        .failure
        .as_ref()
        .map(|failure| failure.to_string());
    let messages = compilation.render_diagnostics() + &failure.unwrap_or_default();
    (messages, lines)
}

/// Where two builds of the program first differ.
fn difference(builds: [Compilation; 2], compared: &mut usize) -> Option<String> {
    let [whole, separate] = [0, 1].map(|index| output(&builds[index]));
    *compared += whole.1.len();
    if whole.0 != separate.0 {
        return Some(format!("messages:\n{}\n---\n{}", whole.0, separate.0));
    }
    let lines = whole.1.iter().zip(&separate.1);
    match lines.into_iter().find(|(l, r)| l != r) {
        Some((l, r)) => Some(format!("\n{l}\n{r}")),
        None if whole.1.len() != separate.1.len() => {
            Some(format!("{} and {} lines", whole.1.len(), separate.1.len()))
        }
        None => None,
    }
}

fn programs(directory: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            programs(&path, into);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "siox")
        {
            into.push(path);
        }
    }
}

fn every_program(builds: impl Fn(&Path) -> Option<[Compilation; 2]>) {
    let mut paths = Vec::new();
    let corpus = std::env::var("SIOX_LIBRARY_CORPUS").expect("SIOX_LIBRARY_CORPUS");
    programs(Path::new(&corpus), &mut paths);
    paths.sort();
    let (mut different, mut compared, mut skipped) = (0, 0, 0);
    let (mut built, mut tests) = (0, 0);
    for path in &paths {
        let Some(builds) = builds(path) else {
            skipped += 1;
            continue;
        };
        built += usize::from(builds[0].succeeded());
        tests += (builds[0].test_plan.as_ref()).map_or(0, |plan| plan.tests.len());
        if let Some(difference) = difference(builds, &mut compared) {
            different += 1;
            println!("{}: {difference}", path.display());
        }
    }
    println!(
        "{} programs, {skipped} skipped, {built} built with {tests} tests, {compared} lines, \
         {different} differ",
        paths.len()
    );
    assert_eq!(different, 0);
}

#[test]
#[ignore = "needs SIOX_LIBRARY_CORPUS, a directory of programs"]
fn every_program_after_core_and_std() {
    every_program(|path| {
        Some([false, true].map(|separate| compile(SourceInput::path(path), separate)))
    });
}

#[test]
#[ignore = "needs SIOX_LIBRARY_CORPUS, a directory of programs"]
fn every_program_with_a_stored_std() {
    let cache = std::env::temp_dir().join(format!("siox_corpus_std_{}", std::process::id()));
    let storing = compiler().with_std_cache(&cache);
    every_program(|path| {
        let request =
            || CompileRequest::new(SourceInput::path(path), Emit::LlvmIr).with_tests(true);
        // The first one stores it, unless another program did.
        storing.compile(request());
        Some([compiler().compile(request()), storing.compile(request())])
    });
    println!("{} files", std::fs::read_dir(&cache).unwrap().count());
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
#[ignore = "needs SIOX_LIBRARY_CORPUS, a directory of programs"]
fn every_program_as_a_library() {
    let file = std::env::temp_dir().join(format!("siox_corpus_{}.smeta", std::process::id()));
    every_program(|path| as_library(path, &file));
    let _ = std::fs::remove_file(file);
}
