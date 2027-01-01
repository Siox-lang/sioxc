//! Link a native Process IR simulator executable.
//!
//! Siox semantics are emitted once by the LLVM backend. Test executables link
//! that design object with a fixed scheduler, CLI, and waveform runtime; this
//! module never translates source or Process IR into per-design C.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use siox::ir::Design;

const LIBFST_API_C: &str = include_str!("../../third_party/libfst/src/fstapi.c");
const LIBFST_API_H: &str = include_str!("../../third_party/libfst/src/fstapi.h");
const LIBFST_FASTLZ_C: &str = include_str!("../../third_party/libfst/src/fastlz.c");
const LIBFST_FASTLZ_H: &str = include_str!("../../third_party/libfst/src/fastlz.h");
const LIBFST_LZ4_C: &str = include_str!("../../third_party/libfst/src/lz4.c");
const LIBFST_LZ4_H: &str = include_str!("../../third_party/libfst/src/lz4.h");
const LIBFST_API_O: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fstapi.o"));
const LIBFST_FASTLZ_O: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fastlz.o"));
const LIBFST_LZ4_O: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/lz4.o"));

const PROCESS_RUNTIME_C: &str = include_str!("../../runtime/process.c");
const PROCESS_RUNTIME_H: &str = include_str!("../../runtime/process.h");
const PROCESS_MAIN_C: &str = include_str!("../../runtime/main.c");
const OUTSIDE_RUNTIME_C: &str = include_str!("../../runtime/outside.c");
const OUTSIDE_RUNTIME_H: &str = include_str!("../../runtime/outside.h");
const HOST_VHPI_C: &str = include_str!("../../runtime/host_vhpi.c");
const HOST_VPI_C: &str = include_str!("../../runtime/host_vpi.c");
const SERVE_C: &str = include_str!("../../runtime/serve.c");
const SERVE_H: &str = include_str!("../../runtime/serve.h");
const SERVE_VPI_C: &str = include_str!("../../runtime/serve_vpi.c");
const SERVE_VHPI_C: &str = include_str!("../../runtime/serve_vhpi.c");
const VPI_H: &str = include_str!("../../runtime/vpi.h");
const VHPI_H: &str = include_str!("../../runtime/vhpi.h");
const WAVE_RUNTIME_C: &str = include_str!("../../runtime/wave.c");
const WAVE_RUNTIME_H: &str = include_str!("../../runtime/wave.h");
const PROCESS_RUNTIME_O: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/process_runtime.o"));
const PROCESS_MAIN_O: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/process_main.o"));
const OUTSIDE_RUNTIME_O: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/outside_runtime.o"));
const HOST_VPI_O: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/host_vpi.o"));
const HOST_VHPI_O: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/host_vhpi.o"));
const SERVE_O: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/serve.o"));
const SERVE_VPI_O: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/serve_vpi.o"));
const SERVE_VHPI_O: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/serve_vhpi.o"));
const WAVE_RUNTIME_O: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/wave_runtime.o"));

static NATIVE_BUILD_SERIAL: AtomicU64 = AtomicU64::new(0);

pub(super) struct BuildRequest<'a> {
    pub design: &'a Design,
    pub sources: &'a siox::diag::SourceMap,
    /// Source-level DWARF from the direct LLVM Process backend.
    pub debug: bool,
    pub output: &'a Path,
    /// Objects and libraries linked in, as given (the C side of `extern "C"`).
    pub link: &'a [std::path::PathBuf],
    pub track_link_inputs: bool,
    /// Partitions optimized and compiled in parallel (rustc's
    /// `-C codegen-units`); ignored with `debug`.
    pub codegen_units: usize,
    pub product: Product,
}

/// What the design is linked into.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Product {
    /// A program that runs its tests.
    Tests,
    /// A library that another simulator loads.
    Plugin,
    /// A program that loads the tools which drive the design.
    Simulator,
}

impl Product {
    /// What the linker is told beside the objects.
    fn link_arguments(self) -> &'static [&'static str] {
        match self {
            Self::Tests => &[],
            // Its own functions, also where the host has one of the same name.
            Self::Plugin => &["-shared", "-Wl,-Bsymbolic", "-ldl"],
            // The functions the tools call, and a commit that forces values.
            Self::Simulator => &[
                "-Wl,--export-dynamic-symbol=vpi_*",
                "-Wl,--export-dynamic-symbol=vhpi_*",
                "-Wl,--wrap=sx_process_commit",
                "-ldl",
            ],
        }
    }
}

pub(super) fn build(request: BuildRequest<'_>) -> Result<Vec<PathBuf>, String> {
    let issues = request.design.validate();
    if !issues.is_empty() {
        return Err(issues.join("; "));
    }
    link_process_runtime(request)
}

fn native_build_dir() -> PathBuf {
    let serial = NATIVE_BUILD_SERIAL.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "siox_process_runtime_{}_{}",
        std::process::id(),
        serial
    ))
}

/// Link one LLVM-emitted design with design-independent runtime objects.
///
/// Runtime sources are a fallback for cross builds or hosts where `build.rs`
/// could not precompile them. They are copied verbatim and contain no design
/// behavior, source statements, or generated dispatcher.
fn link_process_runtime(request: BuildRequest<'_>) -> Result<Vec<PathBuf>, String> {
    let BuildRequest {
        design,
        sources,
        debug,
        output: output_path,
        link,
        track_link_inputs,
        codegen_units,
        product,
    } = request;
    let temporary = std::path::absolute(native_build_dir()).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&temporary).map_err(|error| error.to_string())?;
    let result = (|| {
        let objects =
            siox::llvm::emit_link_objects(design, sources, &temporary, debug, codegen_units)?;

        // Empty embedded objects are intentional fallback markers written by
        // build.rs when the host cannot precompile the fixed runtime.
        let precompiled = [
            PROCESS_RUNTIME_O,
            PROCESS_MAIN_O,
            OUTSIDE_RUNTIME_O,
            HOST_VHPI_O,
            HOST_VPI_O,
            SERVE_O,
            SERVE_VPI_O,
            SERVE_VHPI_O,
            WAVE_RUNTIME_O,
            LIBFST_API_O,
            LIBFST_FASTLZ_O,
            LIBFST_LZ4_O,
        ]
        .iter()
        .all(|contents| !contents.is_empty());

        if track_link_inputs && !precompiled {
            return Err("native linker input tracking requires precompiled runtime objects; runtime source/header tracking is not implemented".into());
        }

        let mut clang = Command::new(siox::compiler::ToolchainInfo::native_linker()?);
        let report = temporary.join("link.inputs");
        if track_link_inputs {
            clang
                .arg("-v")
                .args(["-Xlinker", "--dependency-file", "-Xlinker"])
                .arg(&report);
        }
        clang.args(&objects);
        clang.args(link);
        if precompiled {
            let objects = [
                ("process_runtime.o", PROCESS_RUNTIME_O),
                ("wave_runtime.o", WAVE_RUNTIME_O),
                ("fstapi.o", LIBFST_API_O),
                ("fastlz.o", LIBFST_FASTLZ_O),
                ("lz4.o", LIBFST_LZ4_O),
            ];
            // A program has a main function, a plugin what its host calls.
            let entry: &[(&str, &[u8])] = match product {
                Product::Tests => &[("process_main.o", PROCESS_MAIN_O)],
                Product::Plugin => &[
                    ("outside_runtime.o", OUTSIDE_RUNTIME_O),
                    ("host_vhpi.o", HOST_VHPI_O),
                    ("host_vpi.o", HOST_VPI_O),
                ],
                Product::Simulator => &[
                    ("serve.o", SERVE_O),
                    ("serve_vpi.o", SERVE_VPI_O),
                    ("serve_vhpi.o", SERVE_VHPI_O),
                ],
            };
            for (name, contents) in objects.iter().chain(entry) {
                let path = temporary.join(name);
                std::fs::write(&path, contents).map_err(|error| error.to_string())?;
                clang.arg(path);
            }
        } else {
            let sources = [
                ("process.c", PROCESS_RUNTIME_C),
                ("process.h", PROCESS_RUNTIME_H),
                ("main.c", PROCESS_MAIN_C),
                ("outside.c", OUTSIDE_RUNTIME_C),
                ("outside.h", OUTSIDE_RUNTIME_H),
                ("host_vhpi.c", HOST_VHPI_C),
                ("vhpi.h", VHPI_H),
                ("host_vpi.c", HOST_VPI_C),
                ("vpi.h", VPI_H),
                ("serve.c", SERVE_C),
                ("serve.h", SERVE_H),
                ("serve_vpi.c", SERVE_VPI_C),
                ("serve_vhpi.c", SERVE_VHPI_C),
                ("wave.c", WAVE_RUNTIME_C),
                ("wave.h", WAVE_RUNTIME_H),
                ("fstapi.c", LIBFST_API_C),
                ("fstapi.h", LIBFST_API_H),
                ("fastlz.c", LIBFST_FASTLZ_C),
                ("fastlz.h", LIBFST_FASTLZ_H),
                ("lz4.c", LIBFST_LZ4_C),
                ("lz4.h", LIBFST_LZ4_H),
            ];
            for (name, contents) in sources {
                std::fs::write(temporary.join(name), contents)
                    .map_err(|error| error.to_string())?;
            }
            let entry: &[&str] = match product {
                Product::Tests => &["main.c"],
                Product::Plugin => &["outside.c", "host_vhpi.c", "host_vpi.c"],
                Product::Simulator => &["serve.c", "serve_vpi.c", "serve_vhpi.c"],
            };
            clang
                .arg("-fPIC")
                .args(entry.iter().map(|name| temporary.join(name)))
                .arg(temporary.join("process.c"))
                .arg(temporary.join("wave.c"))
                .arg(temporary.join("fstapi.c"))
                .arg(temporary.join("fastlz.c"))
                .arg(temporary.join("lz4.c"))
                .arg("-I")
                .arg(&temporary);
        }

        let output = clang
            .args(product.link_arguments())
            .args(["-O2", "-lm", "-lz"])
            .arg("-o")
            .arg(output_path)
            .output()
            .map_err(|error| format!("failed to run clang: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "clang failed to link the Process IR simulator:\n{}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        if track_link_inputs {
            let contents = std::fs::read_to_string(&report)
                .map_err(|error| format!("cannot read native linker dependency report: {error}"))?;
            let mut inputs = link_inputs(&contents, output_path, &temporary)?;
            let tools = std::str::from_utf8(&output.stderr)
                .map_err(|_| "Clang link-tool report is not UTF-8")?;
            inputs.extend(clang_link_inputs(tools)?);
            inputs.sort();
            inputs.dedup();
            Ok(inputs)
        } else {
            Ok(Vec::new())
        }
    })();
    let _ = std::fs::remove_dir_all(temporary);
    result
}

/// LLVM's verbose command report quotes executables and escapes quote/backslash/dollar.
fn clang_link_inputs(contents: &str) -> Result<Vec<PathBuf>, String> {
    let invalid = || "unsupported or incomplete Clang link-tool report".to_owned();
    let mut inputs = Vec::new();
    let mut commands = 0;
    for line in contents.lines() {
        let input = if let Some(path) = line.strip_prefix("Configuration file: ") {
            path.to_owned()
        } else if let Some(command) = line.strip_prefix(" \"") {
            let mut characters = command.chars();
            let mut path = String::new();
            loop {
                match characters.next() {
                    Some('"') => {
                        if characters.next() != Some(' ') {
                            return Err(invalid());
                        }
                        break;
                    }
                    Some('\\') => match characters.next() {
                        Some(ch @ ('"' | '\\' | '$')) => path.push(ch),
                        _ => return Err(invalid()),
                    },
                    Some(ch) if !ch.is_control() => path.push(ch),
                    _ => return Err(invalid()),
                }
            }
            commands += 1;
            path
        } else {
            continue;
        };
        if input.is_empty() || input.chars().any(char::is_control) {
            return Err(invalid());
        }
        let path = std::path::absolute(input).map_err(|error| error.to_string())?;
        if !path.is_file() {
            return Err(invalid());
        }
        inputs.push(path);
    }
    if commands == 0 {
        return Err(invalid());
    }
    Ok(inputs)
}

/// Decode GNU ld's per-line report, not arbitrary Make syntax or compiler stdout.
fn link_inputs(contents: &str, output: &Path, temporary: &Path) -> Result<Vec<PathBuf>, String> {
    use std::collections::BTreeSet;
    let invalid = || "unsupported or incomplete native linker dependency report".to_owned();
    if contents.contains(['\r', '\t', '\0']) || !contents.ends_with('\n') {
        return Err(invalid());
    }
    let (rule, stubs) = contents.split_once("\n\n").ok_or_else(invalid)?;
    let mut lines = rule.lines();
    let target = format!("{}: \\", output.to_str().ok_or_else(invalid)?);
    if lines.next() != Some(target.as_str()) {
        return Err(invalid());
    }
    let mut lines = lines.peekable();
    let mut inputs = BTreeSet::new();
    while let Some(line) = lines.next() {
        let line = line.strip_prefix("  ").ok_or_else(invalid)?;
        let path = if lines.peek().is_some() {
            line.strip_suffix(" \\").ok_or_else(invalid)?
        } else {
            line
        };
        if path.is_empty() {
            return Err(invalid());
        }
        inputs.insert(path);
    }
    let stubs = stubs
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| line.strip_suffix(':').ok_or_else(invalid))
        .collect::<Result<BTreeSet<_>, _>>()?;
    if inputs.is_empty() || inputs != stubs {
        return Err(invalid());
    }
    let mut external = BTreeSet::new();
    let owned = temporary
        .canonicalize()
        .map_err(|error| error.to_string())?;
    for path in inputs {
        let path = std::path::absolute(path).map_err(|error| error.to_string())?;
        let resolved = path.canonicalize().map_err(|error| error.to_string())?;
        if !resolved.starts_with(&owned) {
            if !path.is_file() {
                return Err(format!(
                    "native linker input is not a regular file: {}",
                    path.display()
                ));
            }
            external.insert(path);
        }
    }
    if external.is_empty() {
        return Err(invalid());
    }
    Ok(external.into_iter().collect())
}

#[cfg(all(test, target_os = "linux"))]
mod link_input_tests {
    use super::*;

    #[test]
    fn report_decoder_preserves_literal_external_paths_and_rejects_partial_records() {
        let root = std::env::temp_dir().join(format!("siox-link-report-{}", std::process::id()));
        let temporary = root.join("owned");
        std::fs::create_dir_all(&temporary).unwrap();
        let object = temporary.join("design.o");
        let library = root.join("library #cash$colon:space ?\\.so");
        std::fs::write(&object, "embedded object").unwrap();
        std::fs::write(&library, "library bytes").unwrap();
        let output = root.join("native executable");
        let report = format!(
            "{}: \\\n  {} \\\n  {}\n\n{}:\n\n{}:\n",
            output.display(),
            object.display(),
            library.display(),
            object.display(),
            library.display()
        );
        assert_eq!(
            link_inputs(&report, &output, &temporary)
                .unwrap()
                .as_slice(),
            std::slice::from_ref(&library)
        );
        let quoted = library
            .to_str()
            .unwrap()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$");
        let trace = format!(
            "Configuration file: {}\n \"{quoted}\" \"argument\"\n",
            library.display()
        );
        assert_eq!(
            clang_link_inputs(&trace).unwrap(),
            [library.clone(), library.clone()]
        );
        for malformed in [
            String::new(),
            " \"/unterminated".into(),
            " \"/bad\\q\" argument\n".into(),
            format!("Configuration file: /missing\n \"{quoted}\" argument\n"),
        ] {
            assert!(clang_link_inputs(&malformed).is_err());
        }
        for malformed in [
            report.trim_end().to_owned(),
            report.replace("native executable:", "wrong output:"),
            report.replace(&format!("{}:\n", library.display()), ""),
            report.replace("  ", " "),
            format!("{report}unrecognized line\n"),
            report.replace(library.to_str().unwrap(), temporary.to_str().unwrap()),
        ] {
            assert!(
                link_inputs(&malformed, &output, &temporary).is_err(),
                "{malformed:?}"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
