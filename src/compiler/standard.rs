//! `core` and `std`, checked once and kept: a build that needs the same modules of
//! them reads the file an earlier one wrote.
//!
//! There is a file for each combination of modules that programs take, and most programs
//! take the same. Its name is a hash of everything the result depends on, so a
//! file is never out of date, only unused. A file that cannot be read or written costs
//! nothing but the time it would have saved.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::{libraries, CheckedUnits, Compilation};
use crate::diag::{DiagnosticSink, FileId};
use crate::ir::logic_tables::LogicTables;
use crate::library::{self, Header, LibraryError, Program, Unit, Written};
use crate::resolve::CrateIdentity;
use crate::syntax::lexer::Lexer;
use crate::syntax::parser::FileOperators;

/// How many files stay when one is written: those used last. The others are mostly of
/// compilers and libraries that were replaced.
const KEPT: usize = 64;

/// Where this user's builds keep what they can share: `SIOX_CACHE_DIR`, which may be
/// empty for nowhere, or the system's place for such files.
pub fn cache_directory() -> Option<PathBuf> {
    if let Some(directory) = std::env::var_os("SIOX_CACHE_DIR") {
        return (!directory.is_empty()).then(|| directory.into());
    }
    let variable = |name| std::env::var_os(name).map(PathBuf::from);
    let caches = if cfg!(windows) {
        variable("LOCALAPPDATA")
    } else {
        // The XDG specification has a relative path ignored.
        let given = variable("XDG_CACHE_HOME").filter(|path| path.is_absolute());
        given.or_else(|| Some(variable("HOME")?.join(".cache")))
    };
    Some(caches.filter(|path| path.is_absolute())?.join("siox"))
}

/// What a build does for `core` and `std`.
pub(super) enum Standard {
    /// Check them, and write the result here, if anywhere.
    Checked(Option<PathBuf>),
    /// Take them from this file.
    Stored(Box<Stored>),
}

/// A file that was read. Its sections are not looked at yet.
pub(super) struct Stored {
    pub(super) path: PathBuf,
    pub(super) header: Header,
    bytes: Vec<u8>,
}

/// Every source file below `directory`, by the module it is: `under` and its path.
fn sources(
    directory: &Path,
    under: &str,
    found: &mut BTreeMap<String, String>,
) -> std::io::Result<()> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        let module = format!("{under}::{name}");
        if entry.file_type()?.is_dir() {
            sources(&path, &module, found)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension == "siox")
        {
            found.insert(module, std::fs::read_to_string(&path)?);
        }
    }
    Ok(())
}

/// A hash of parts, each apart from the next.
fn key<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> u64 {
    let mut bytes = Vec::new();
    for part in parts {
        bytes.extend((part.len() as u64).to_le_bytes());
        bytes.extend(part);
    }
    library::hash(&bytes)
}

/// The modules each one imports.
type Imports = HashMap<String, Vec<String>>;

/// What every module of `core` and `std` imports: from the file an earlier build wrote,
/// a line for each module, or from their text.
fn imports(path: &Path, sources: &BTreeMap<String, String>) -> Imports {
    if let Ok(text) = std::fs::read_to_string(path) {
        // The last line is there if all are.
        if let Some(lines) = text.strip_suffix("end\n") {
            mark_used(path);
            return (lines.lines())
                .filter_map(|line| {
                    let mut names = line.split(' ').map(str::to_string);
                    Some((names.next()?, names.collect()))
                })
                .collect();
        }
    }
    let core = super::CORE.iter().map(|(name, text)| {
        let name = format!("core::{}", name.replace('/', "::"));
        (name, *text)
    });
    let std = (sources.iter()).map(|(name, text)| (name.clone(), text.as_str()));
    let imports: Imports = (core.chain(std))
        .map(|(module, text)| {
            let tokens = Lexer::new(FileId(0), text).tokenize(&mut DiagnosticSink::new());
            let imported = super::discover_import_modules(text, &tokens, &HashMap::new());
            (
                module,
                imported.iter().map(|path| path.join("::")).collect(),
            )
        })
        .collect();
    let mut lines: Vec<_> = (imports.iter())
        .map(|(module, imported)| format!("{module} {}\n", imported.join(" ")))
        .collect();
    lines.sort();
    replace(path, format!("{}end\n", lines.concat()).as_bytes());
    imports
}

/// What importing the modules `wanted` takes of `core` and `std`, in one order for every
/// program, and the file for it in `directory`. `None` if they cannot be read.
pub(super) fn place(
    directory: &Path,
    std_root: &Path,
    wanted: Vec<String>,
) -> Option<(BTreeSet<String>, PathBuf)> {
    let mut files = BTreeMap::new();
    sources(std_root, "std", &mut files).ok()?;
    let absolute = std::fs::canonicalize(std_root).ok()?;
    let target = libraries::target();
    // `core` is in the compiler. Messages show the paths of `std` as they were given.
    let parts = [
        &library::compiler_build().to_le_bytes()[..],
        target.as_bytes(),
        std_root.as_os_str().as_encoded_bytes(),
        absolute.as_os_str().as_encoded_bytes(),
    ];
    let texts = (files.iter()).flat_map(|(module, text)| [module.as_bytes(), text.as_bytes()]);
    let library = key(parts.into_iter().chain(texts));
    let imports = imports(
        &directory.join(format!("std-{library:016x}.imports")),
        &files,
    );
    let mut modules = BTreeSet::new();
    let mut waiting = wanted;
    while let Some(module) = waiting.pop() {
        // One that does not exist is reported by the build.
        if let Some(imported) = imports.get(&module) {
            if modules.insert(module) {
                waiting.extend(imported.iter().cloned());
            }
        }
    }
    let names = modules.iter().map(|module| module.as_bytes());
    let name = key([&library.to_le_bytes()[..]].into_iter().chain(names));
    let path = directory.join(format!("std-{name:016x}.smeta"));
    Some((modules, path))
}

/// [`remove_old`] goes by this.
fn mark_used(path: &Path) {
    let _ = (std::fs::File::options().write(true).open(path))
        .and_then(|file| file.set_modified(std::time::SystemTime::now()));
}

/// The file at `path`, if an earlier build wrote it.
pub(super) fn read(path: &Path) -> Option<Stored> {
    let bytes = std::fs::read(path).ok()?;
    let header = library::header(&bytes).ok()?;
    mark_used(path);
    Some(Stored {
        path: path.to_path_buf(),
        header,
        bytes,
    })
}

impl Standard {
    /// The file it is in, or will be.
    pub(super) fn path(&self) -> Option<&Path> {
        match self {
            Self::Checked(path) => path.as_deref(),
            Self::Stored(stored) => Some(&stored.path),
        }
    }
}

impl Stored {
    /// Make these the units that are checked, before any other.
    pub(super) fn load(
        &self,
        result: &mut Compilation,
        done: &mut CheckedUnits,
        operators: &mut FileOperators,
    ) -> Result<(), LibraryError> {
        libraries::add(&self.bytes, &[], result, done, operators)
    }
}

/// Keep `core` and `std` as they were checked, for the next build.
pub(super) fn write(
    path: &Path,
    result: &Compilation,
    done: &CheckedUnits,
    operators: &FileOperators,
) {
    let written: Vec<_> = (done.written.iter())
        .map(|module| Written {
            module: module.clone(),
            operators: super::listed_operators(&operators[&module.span.file]),
        })
        .collect();
    let program = Program {
        sources: &result.sources,
        modules: &done.modules,
        resolved: &done.resolved,
        typed: &done.typed,
        expansions: &result.macro_expansions,
        written: &written,
    };
    let unit = Unit {
        identity: CrateIdentity::new("std", ""),
        target: libraries::target(),
        cfg: Vec::new(),
        dependencies: Vec::new(),
    };
    let every = (0..done.modules.len()).collect();
    let Ok(bytes) = library::encode(&program, Some(&every), &unit) else {
        return;
    };
    replace(path, &bytes);
}

/// The file of the logic tables of the `core` and `std` that are stored at `path`.
fn tables_path(path: &Path) -> PathBuf {
    path.with_extension("tables")
}

/// The logic tables that go with the `core` and `std` at `path`, for the files that are
/// theirs in this build.
pub(super) fn read_tables(path: &Path, files: HashSet<FileId>) -> LogicTables {
    let path = tables_path(path);
    let known = (std::fs::read(&path).ok()).and_then(|bytes| library::decode_tables(&bytes));
    if known.is_some() {
        mark_used(&path);
    }
    LogicTables {
        files,
        known: known.unwrap_or_default(),
        added: false,
    }
}

/// Keep the tables if this build computed one.
pub(super) fn write_tables(path: &Path, tables: &LogicTables) {
    if tables.added {
        if let Some(bytes) = library::encode_tables(&tables.known) {
            replace(&tables_path(path), &bytes);
        }
    }
}

/// Write a file that other builds may read or write now: it appears whole.
fn replace(path: &Path, bytes: &[u8]) {
    let Some(directory) = path.parent() else {
        return;
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let unfinished = path.with_extension(format!("{}-{number}.tmp", std::process::id()));
    let written = std::fs::create_dir_all(directory)
        .and_then(|()| std::fs::write(&unfinished, bytes))
        .and_then(|()| std::fs::rename(&unfinished, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&unfinished);
        return;
    }
    remove_old(directory);
}

fn remove_old(directory: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut files: Vec<_> = (entries.flatten())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("std-"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    files.sort();
    let old = files.len().saturating_sub(KEPT);
    for (_, path) in &files[..old] {
        let _ = std::fs::remove_file(path);
    }
}
