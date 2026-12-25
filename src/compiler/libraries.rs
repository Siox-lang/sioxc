//! Compiled libraries of a build: which files, in which order, and adding one to the
//! session. The caller names every path; nothing here looks for packages.

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::{
    module_inputs, CheckedUnits, Compilation, CompileFailure, CompileRequest, FailureKind,
};
use crate::diag::FileId;
use crate::library::{
    self, Dependency, Expansion, Expected, Header, LibraryError, Offsets, Outside, Program, Unit,
};
use crate::resolve::CrateIdentity;
use crate::syntax::macros::MacroExpansion;
use crate::syntax::parser::FileOperators;

/// A compiled library the program uses: `--extern NAME=PATH`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extern {
    /// How this build calls it. Its declarations keep their own identity.
    pub name: String,
    /// The file.
    pub path: PathBuf,
}

/// A library file that was read. Its sections are not looked at yet.
pub(super) struct Found {
    pub(super) path: PathBuf,
    pub(super) header: Header,
    bytes: Vec<u8>,
    /// The names the program has for it; none for a library of a library.
    pub(super) names: Vec<String>,
}

impl Found {
    /// The module of its entry file.
    pub(super) fn root(&self) -> &str {
        let entry = self.header.interface.modules.first();
        entry.map_or("", |module| module.name.as_str())
    }

    /// Whether `module` is this library's: its root, one below, or one it was compiled
    /// with (`--module`, or a file beside its entry file).
    pub(super) fn holds(&self, module: &str) -> bool {
        let modules = &self.header.interface.modules;
        super::is_below(module, self.root()) || modules.iter().any(|head| head.name == module)
    }

    fn dependency(&self) -> Dependency {
        Dependency {
            identity: self.header.unit.identity.clone(),
            hash: self.header.hash,
        }
    }
}

fn failure(path: &Path, error: impl std::fmt::Display) -> CompileFailure {
    invalid(format!("library {}: {error}", path.display()))
}

fn invalid(message: String) -> CompileFailure {
    CompileFailure::new(FailureKind::Input, message)
}

fn read(path: &Path) -> Result<Found, CompileFailure> {
    let bytes = std::fs::read(path).map_err(|error| failure(path, error))?;
    let header = library::header(&bytes).map_err(|error| failure(path, error))?;
    if header.interface.modules.is_empty() {
        return Err(failure(path, "it has no modules"));
    }
    Ok(Found {
        path: path.to_path_buf(),
        header,
        bytes,
        names: Vec::new(),
    })
}

/// Read the libraries the program names and, from `directories`, the ones they were
/// compiled with; each comes after those it needs.
pub(super) fn find(
    named: &[Extern],
    directories: &[PathBuf],
) -> Result<Vec<Found>, CompileFailure> {
    let mut waiting: Vec<Found> = Vec::new();
    for Extern { name, path } in named {
        module_inputs::segments(name)?;
        let mut found = read(path)?;
        if let Some(same) =
            (waiting.iter_mut()).find(|known| known.header.hash == found.header.hash)
        {
            same.names.push(name.clone());
            continue;
        }
        found.names.push(name.clone());
        waiting.push(found);
    }
    // Every library of a library, from the first directory that has it.
    let mut listed: Option<Vec<(u64, PathBuf)>> = None;
    let mut next = 0;
    while next < waiting.len() {
        for needed in waiting[next].header.unit.dependencies.clone() {
            if waiting.iter().any(|known| known.dependency() == needed) {
                continue;
            }
            let listed = listed.get_or_insert_with(|| list(directories));
            // One of another build is reported when the library that needs it is read.
            let found = (listed.iter())
                .filter(|(hash, _)| *hash == needed.hash)
                .filter_map(|(_, path)| read(path).ok())
                .find(|found| found.dependency() == needed);
            waiting.extend(found);
        }
        next += 1;
    }
    for (index, found) in waiting.iter().enumerate() {
        for other in &waiting[..index] {
            let mut modules = found.header.interface.modules.iter();
            if let Some(module) = modules.find(|module| other.holds(&module.name)) {
                return Err(invalid(format!(
                    "libraries {} and {} both hold module `{}`; compile it as a library that \
                     both use",
                    other.path.display(),
                    found.path.display(),
                    module.name
                )));
            }
        }
    }
    // What a library needs has a hash that is in its own, so there is no circle.
    let mut ordered: Vec<Found> = Vec::new();
    while !waiting.is_empty() {
        let ready = waiting.iter().position(|found| {
            let needed = &found.header.unit.dependencies;
            !waiting
                .iter()
                .any(|other| needed.contains(&other.dependency()))
        });
        ordered.push(waiting.remove(ready.unwrap_or(0)));
    }
    Ok(ordered)
}

/// The libraries in these directories, by their hash. Of each file only the start is
/// read: a build tool has all libraries of a project in one directory.
fn list(directories: &[PathBuf]) -> Vec<(u64, PathBuf)> {
    let extension = super::FileArtifact::Metadata.default_path(Path::new("library"));
    let mut found = Vec::new();
    for directory in directories {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        let mut paths: Vec<_> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension() == extension.extension())
            .collect();
        paths.sort();
        found.extend(paths.into_iter().filter_map(|path| {
            let mut start = [0; library::PREFIX];
            let mut file = std::fs::File::open(&path).ok()?;
            file.read_exact(&mut start).ok()?;
            Some((library::listed_hash(&start)?, path))
        }));
    }
    found
}

/// What a library is compiled for: the platform whose facts `cfg` had. LLVM has another
/// name for it, which a compiler without LLVM does not know.
pub(super) fn target() -> String {
    super::toolchain::ToolchainInfo::current().host.to_string()
}

/// Add the libraries to the units that are checked, which are `core` and `std`.
pub(super) fn load(
    libraries: &[Found],
    result: &mut Compilation,
    done: &mut CheckedUnits,
    operators: &mut FileOperators,
) -> Result<(), CompileFailure> {
    let mut known: Vec<Dependency> = Vec::new();
    for found in libraries {
        add(&found.bytes, &known, result, done, operators)
            .map_err(|error| failure(&found.path, error))?;
        known.push(found.dependency());
        result.libraries.push(found.path.clone());
    }
    Ok(())
}

/// Add the library in `bytes` to the units that are checked; `known` are those that a
/// library may have been compiled with.
pub(super) fn add(
    bytes: &[u8],
    known: &[Dependency],
    result: &mut Compilation,
    done: &mut CheckedUnits,
    operators: &mut FileOperators,
) -> Result<(), LibraryError> {
    let base = Offsets {
        files: result.sources.iter().len() as u32,
        definitions: done.resolved.defs().len() as u32,
        expansions: result.macro_expansions.len() as u32,
    };
    let outside = Outside::of(&Program {
        sources: &result.sources,
        modules: &done.modules,
        resolved: &done.resolved,
        typed: &done.typed,
        expansions: &result.macro_expansions,
        written: &[],
    });
    let expected = Expected {
        target: &target(),
        cfg: None,
        identity: None,
        dependencies: known,
    };
    let mut library = library::decode(bytes, &expected, base, &outside)?;
    for written in std::mem::take(&mut library.written) {
        let words = written.operators.into_iter();
        operators.insert(
            written.module.span.file,
            Rc::new(words.map(|word| (word.symbol, word.precedence)).collect()),
        );
        done.written.push(written.module);
    }
    let expansions = library.append_to(
        &mut result.sources,
        &mut done.modules,
        &mut done.resolved,
        &mut done.typed,
    )?;
    for Expansion { name, call } in expansions {
        let word = name.rsplit("::").next().unwrap_or(&name).to_string();
        result.diagnostics.record_expansion(call, word);
        result.macro_expansions.push(MacroExpansion {
            name,
            definition: call,
            call,
            parent: None,
            depth: 0,
            text: String::new(),
        });
    }
    Ok(())
}

/// The library file of the crate that was just checked: the modules of `result` but
/// those of `core`, `std`, other libraries and source crates.
pub(super) fn encode(
    result: &Compilation,
    resolved: &crate::resolve::Resolved,
    typed: &crate::types::Typed,
    request: &CompileRequest,
    identity: &CrateIdentity,
    sources: &HashMap<String, CrateIdentity>,
    libraries: &[Found],
) -> Result<Vec<u8>, LibraryError> {
    let root = result
        .modules
        .first()
        .map(super::module_name)
        .unwrap_or_default();
    let of_library = super::is_library_name(&root);
    let own: HashSet<usize> = (result.modules.iter().enumerate())
        .filter(|(_, module)| {
            let name = super::module_name(module);
            !resolved.is_imported(module)
                && super::is_library_name(&name) == of_library
                && !sources.contains_key(&name)
        })
        .map(|(index, _)| index)
        .collect();
    let mut dependencies: Vec<Dependency> = (libraries.iter())
        .filter(|found| !found.names.is_empty())
        .map(Found::dependency)
        .collect();
    // A crate given as source has no file, so no build has the one with this hash.
    let mut given: Vec<_> = sources
        .values()
        .filter(|crate_| *crate_ != identity)
        .collect();
    given.sort_by(|a, b| (&a.name, &a.metadata).cmp(&(&b.name, &b.metadata)));
    given.dedup();
    dependencies.extend(given.into_iter().map(|identity| Dependency {
        identity: identity.clone(),
        hash: 0,
    }));
    library::encode(
        &Program {
            sources: &result.sources,
            modules: &result.modules,
            resolved,
            typed,
            expansions: &result.macro_expansions,
            written: &result.written,
        },
        Some(&own),
        &Unit {
            identity: identity.clone(),
            target: target(),
            cfg: request.cfg.clone(),
            dependencies,
        },
    )
}

/// The files of the libraries, for what is reported and tested once, there.
pub(super) fn files(done: &CheckedUnits) -> HashSet<FileId> {
    (done.modules.iter())
        .filter(|module| !super::is_library_name(&super::module_name(module)))
        .flat_map(|module| {
            std::iter::once(module.span.file).chain(module.derived_files.iter().copied())
        })
        .collect()
}
