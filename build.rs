//! Check that the vendored-by-reference sources are present.
//!
//! `third_party/libfst` is a git submodule. Fixed native runtime sources are
//! compiled to objects embedded in `sioxc`; these objects contain no per-design
//! generated code. A clone made without
//! `--recursive` leaves libfst empty, and the failure would otherwise be a raw
//! "couldn't read .../fstapi.c" pointing inside the compiler rather than at
//! the thing the reader has to do.

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "src/library/hash.rs"]
mod hash;

/// libfst's core translation unit. Its absence is what the submodule
/// check below reports on, since every other source lives beside it.
const LIBFST: &str = "third_party/libfst/src/fstapi.c";
/// C sources precompiled once into design-independent objects, as
/// `(source path, object file name)` pairs. Order is irrelevant; the
/// list is the whole contract between this script and the linker in
/// `driver::build`.
const RUNTIME_SOURCES: [(&str, &str); 12] = [
    ("third_party/libfst/src/fstapi.c", "fstapi.o"),
    ("third_party/libfst/src/fastlz.c", "fastlz.o"),
    ("third_party/libfst/src/lz4.c", "lz4.o"),
    ("runtime/process.c", "process_runtime.o"),
    ("runtime/main.c", "process_main.o"),
    ("runtime/wave.c", "wave_runtime.o"),
    ("runtime/outside.c", "outside_runtime.o"),
    ("runtime/host_vhpi.c", "host_vhpi.o"),
    ("runtime/host_vpi.c", "host_vpi.o"),
    ("runtime/serve.c", "serve.o"),
    ("runtime/serve_vpi.c", "serve_vpi.o"),
    ("runtime/serve_vhpi.c", "serve_vhpi.o"),
];

/// Everything the runtime objects are made from.
fn runtime_inputs() -> impl Iterator<Item = String> {
    let fst = [
        "fstapi.c", "fstapi.h", "fastlz.c", "fastlz.h", "lz4.c", "lz4.h",
    ];
    let runtime = [
        "process.c",
        "process.h",
        "main.c",
        "wave.c",
        "wave.h",
        "outside.c",
        "outside.h",
        "host_vhpi.c",
        "vhpi.h",
        "host_vpi.c",
        "vpi.h",
        "serve.c",
        "serve.h",
        "serve_vpi.c",
        "serve_vhpi.c",
    ];
    fst.map(|name| format!("third_party/libfst/src/{name}"))
        .into_iter()
        .chain(runtime.map(|name| format!("runtime/{name}")))
}

/// Compile the design-independent native runtimes once with `sioxc` itself.
///
/// The resulting objects are embedded in the compiler and merely copied when
/// a simulator is linked. Failure is deliberately non-fatal: cross builds and
/// machines without clang can still build the object-only compiler, and the
/// native simulator builder retains its source-compilation fallback.
///
/// The script runs again for every change in `src`; the objects are made again only
/// when their sources or `PATH` changed, or when one is missing.
fn precompile_runtime(out_dir: &Path) {
    let enabled = std::env::var_os("CARGO_FEATURE_LLVM").is_some();
    let native = std::env::var_os("HOST") == std::env::var_os("TARGET");
    let mut inputs = std::env::var_os("PATH")
        .unwrap_or_default()
        .into_encoded_bytes();
    for input in runtime_inputs() {
        inputs.extend(std::fs::read(input).unwrap_or_default());
    }
    let made_from = format!("{:016x} {enabled} {native}", hash::xxh64(&inputs));
    let stamp = out_dir.join("runtime.hash");
    let complete = RUNTIME_SOURCES.iter().all(|(_, object)| {
        std::fs::metadata(out_dir.join(object)).is_ok_and(|object| object.len() > 0)
    });
    if complete && std::fs::read_to_string(&stamp).is_ok_and(|old| old == made_from) {
        return;
    }
    for (source, object) in RUNTIME_SOURCES {
        let source = Path::new(source);
        let output = out_dir.join(object);
        let compiled = enabled
            && native
            && Command::new("clang")
                .args(["-O2", "-fPIC", "-c"])
                .arg(source)
                .arg("-I")
                .arg(source.parent().expect("runtime source directory"))
                .arg("-I")
                .arg("third_party/libfst/src")
                .arg("-o")
                .arg(&output)
                .status()
                .is_ok_and(|status| status.success());
        if !compiled {
            std::fs::write(&output, []).unwrap_or_else(|error| {
                panic!("failed to create runtime object fallback marker: {error}")
            });
        }
    }

    std::fs::write(&stamp, made_from).expect("write to OUT_DIR");
    if enabled
        && native
        && RUNTIME_SOURCES.iter().any(|(_, object)| {
            std::fs::metadata(out_dir.join(object)).is_ok_and(|metadata| metadata.len() == 0)
        })
    {
        println!(
            "cargo:warning=clang could not precompile the native runtime; \
             simulator builds will compile it from source"
        );
    }
}

/// Every file below `path`, in one order on every machine.
fn files(path: &Path, into: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut entries: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for entry in entries {
        if entry.is_dir() {
            files(&entry, into);
        } else if entry.extension().is_some_and(|e| e == "rs" || e == "siox") {
            into.push(entry);
        }
    }
}

/// Name this compiler by its own sources: a compiled library is read only by the
/// build that wrote it (`src/library`). The version and the commit do not say what
/// an uncommitted change does to the trees, and a time or a path would make each
/// build another compiler. The features change machine code, which a library does
/// not have, so the language server, built without LLVM, reads what `sioxc` wrote.
fn name_compiler() {
    let mut sources = vec![PathBuf::from("build.rs"), PathBuf::from("Cargo.toml")];
    for directory in ["src", "core"] {
        println!("cargo:rerun-if-changed={directory}");
        files(Path::new(directory), &mut sources);
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let mut hashes = Vec::new();
    for source in sources {
        let text = std::fs::read(&source).unwrap_or_else(|e| panic!("{}: {e}", source.display()));
        hashes.extend(
            hash::xxh64(source.to_string_lossy().replace('\\', "/").as_bytes()).to_le_bytes(),
        );
        hashes.extend(hash::xxh64(&text).to_le_bytes());
    }
    println!("cargo:rustc-env=SIOX_BUILD={:016x}", hash::xxh64(&hashes));
}

fn main() {
    name_compiler();
    for name in [
        "ARCH",
        "OS",
        "ENV",
        "VENDOR",
        "FAMILY",
        "ENDIAN",
        "POINTER_WIDTH",
    ] {
        let value = std::env::var(format!("CARGO_CFG_TARGET_{name}")).unwrap_or_default();
        println!("cargo:rustc-env=SIOX_HOST_{name}={value}");
    }
    println!(
        "cargo:rustc-env=SIOX_HOST={}",
        std::env::var("TARGET").expect("Cargo sets TARGET")
    );
    println!("cargo:rerun-if-env-changed=PATH");
    for input in runtime_inputs() {
        println!("cargo:rerun-if-changed={input}");
    }
    if !Path::new(LIBFST).exists() {
        println!(
            "cargo:warning=third_party/libfst is empty — the FST writer is a git \
             submodule. Run `git submodule update --init --recursive`."
        );
        panic!(
            "missing submodule third_party/libfst\n\
             \n\
             The native FST waveform writer is vendored by reference. Fetch it with:\n\
             \n    git submodule update --init --recursive\n"
        );
    }

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    precompile_runtime(&out_dir);
}
