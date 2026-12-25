//! Compiled libraries: the four things a build has after checking (trees, sources,
//! [`Resolved`] and [`Typed`]) as bytes, and back.
//!
//! ```text
//! magic, format, compiler | length and hash of the head | head | sections
//! ```
//!
//! The head is a [`Header`]: for whom the library was compiled, and a table of
//! contents with the length, hash and storage of each [`Section`]. A reader checks
//! all of it before it decodes anything.
//!
//! What is written is listed once, a line per type, in `trees.rs`, `resolved.rs`
//! and `typed.rs`; `wire.rs` says how. The last two are children of `resolve` and
//! `types`, whose tables are private to them, so `wire` is below those stages
//! though it stands here. Session numbers (files, definitions,
//! macro expansions) count from zero inside a library, and the reader adds
//! [`Offsets`]. What a library uses of another one is written by its persistent
//! identity and looked up in [`Outside`].
//!
//! Only the compiler build that wrote a file reads it: the tree changes several
//! times a month, and a library is rebuilt from its source.

use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::diag::{FileId, SourceFile, SourceMap, Span};
use crate::ir::logic_tables::LogicTable;
use crate::resolve::{CrateIdentity, DefId, PersistentDefId, Resolved};
use crate::syntax::macros::MacroExpansion;
use crate::syntax::Module;
use crate::types::{Elsewhere, Typed};

mod error;
mod hash;
mod outline;
#[cfg(test)]
mod tests;
mod trees;
pub(crate) mod wire;

pub use error::{Damage, LibraryError};
use hash::xxh64;
pub(crate) use outline::outline;
use wire::{own_number, renumber, wire, Numbers, Reader, Table, Wire, Writer};

const MAGIC: &[u8; 8] = b"\x7fsioxlib";
/// The layout of the head. What the sections hold follows the compiler build.
const FORMAT: u32 = 1;
/// Magic, format, compiler, and the length and hash of the head.
pub(crate) const PREFIX: usize = 8 + 4 + 8 + 4 + 8;
/// The only storage there is: the bytes as they are.
const PLAIN: u8 = 0;
/// Trees are read and written by recursion, a level for each operator of a chain.
const STACK: usize = 1 << 29;

/// This compiler, as `build.rs` found it: a hash of its sources. Two builds of one source
/// have the same, whatever their features, and any change to the trees or to what the
/// checker stores in them another, committed or not.
pub fn compiler_build() -> u64 {
    u64::from_str_radix(env!("SIOX_BUILD"), 16).expect("build.rs writes a hexadecimal hash")
}

/// The parts of a file, each with its own table of text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    /// Items, signatures, and what names mean.
    Declarations,
    /// Functions and processes, and the types of their expressions.
    Bodies,
    /// Names, text and paths of the source files, for messages.
    Sources,
    /// Macros, and calls as they were written.
    Macros,
    /// The modules as they were parsed.
    Written,
    /// Reserved: declarations that are not public.
    Private,
    /// Reserved: computed constants and logic tables.
    Constants,
    /// Reserved: machine code.
    Code,
}

impl Section {
    pub(crate) const ALL: [Self; 8] = [
        Self::Declarations,
        Self::Bodies,
        Self::Sources,
        Self::Macros,
        Self::Written,
        Self::Private,
        Self::Constants,
        Self::Code,
    ];
    /// How many of them, from the first, this compiler writes and reads.
    const USED: usize = 5;
}

/// One section in the table of contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contents {
    /// Which section.
    pub section: Section,
    /// How it is stored: 0 is plain, anything else is reserved.
    pub storage: u8,
    /// Reserved: what the storage needs to know.
    pub parameters: Vec<u8>,
    /// Its bytes in the file; `None` if it was left out.
    pub length: Option<u64>,
    /// XXH64 of those bytes.
    pub hash: u64,
}

/// A library that another one was compiled with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    /// Which library.
    pub identity: CrateIdentity,
    /// Its [`Header::hash`] at the time.
    pub hash: u64,
}

/// For whom a library is compiled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    /// The library itself.
    pub identity: CrateIdentity,
    /// The target triple.
    pub target: String,
    /// Its `--cfg` options.
    pub cfg: Vec<String>,
    /// What it was compiled with.
    pub dependencies: Vec<Dependency>,
}

/// What a file says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// For whom it was compiled; the options sorted.
    pub unit: Unit,
    /// What a build needs to know before it reads the sections.
    pub interface: Interface,
    /// Its sections, in the order of the file.
    pub contents: Vec<Contents>,
    /// The hash of the head, and so of every section: a library is the same
    /// exactly when this is.
    pub hash: u64,
}

/// What finding modules and reading operators takes: a build does both before it has
/// what a library refers to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Interface {
    /// The library's modules, the one of its entry file first.
    pub modules: Vec<ModuleHead>,
    /// The modules of `core` and `std` it was checked with.
    pub standard: Vec<OutsideFile>,
}

/// A module of a library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleHead {
    /// Its path.
    pub name: String,
    /// The custom operators its file declares and the ones it imports, sorted: what
    /// its expressions, and the bodies of its macros, are read with.
    pub operators: Vec<Operator>,
}

/// The head as it is written.
struct Head {
    unit: Unit,
    interface: Interface,
    /// Reserved: 0.
    kind: u8,
    contents: Vec<Contents>,
}

wire! {
    struct LogicTable {
        owner, values, binary, unknown, high_impedance, binary_ops, unary_ops
    }
    enum Section { Declarations, Bodies, Sources, Macros, Written, Private, Constants, Code }
    struct Contents { section, storage, parameters, length, hash }
    struct Dependency { identity, hash }
    struct Unit { identity, target, cfg, dependencies }
    struct Interface { modules, standard }
    struct ModuleHead { name, operators }
    struct Head { unit, interface, kind, contents }
    struct OutsideFile { module, hash }
    struct Expansion { name, call }
    struct Written { module, operators }
    struct Operator { symbol, precedence }
}

/// What a reader insists on.
#[derive(Clone, Debug, Default)]
pub struct Expected<'a> {
    /// The target triple of the build.
    pub target: &'a str,
    /// The options the library must be compiled with, if that matters.
    pub cfg: Option<&'a [String]>,
    /// The library that must be in the file.
    pub identity: Option<&'a CrateIdentity>,
    /// Every library of the build so far. What the file was compiled with must be
    /// among them, unchanged.
    pub dependencies: &'a [Dependency],
}

/// Numbers of files, definitions and macro expansions: how many a session has
/// before a library is added to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offsets {
    /// Source files.
    pub files: u32,
    /// Definitions.
    pub definitions: u32,
    /// Macro expansions.
    pub expansions: u32,
}

/// A source file of another library: a file name says where it was once.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct OutsideFile {
    /// The module it belongs to.
    pub module: String,
    /// XXH64 of its text.
    pub hash: u64,
}

/// A macro call that was expanded, as [`Span::expansion`] counts them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expansion {
    /// The macro, with its module.
    pub name: String,
    /// The call.
    pub call: Span,
}

/// A custom operator, by the key it has in expressions.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Operator {
    /// Its word or punctuation.
    pub symbol: String,
    /// How tightly it binds.
    pub precedence: u8,
}

/// A module as it was parsed, without the bodies. The passes before resolution work
/// on a whole program and take from other modules what those have lost afterwards:
/// macros, enums with payloads, associated types, the methods of entities.
#[derive(Clone, Debug)]
pub struct Written {
    /// Its tree, before anything was expanded.
    pub module: Module,
    /// As [`ModuleHead::operators`].
    pub operators: Vec<Operator>,
}

/// A checked program, as a [`Compilation`](crate::compiler::Compilation) has it
/// before elaboration.
#[derive(Clone, Copy)]
pub struct Program<'a> {
    /// Every source file.
    pub sources: &'a SourceMap,
    /// The trees after every rewrite.
    pub modules: &'a [Module],
    /// What names mean.
    pub resolved: &'a Resolved,
    /// What expressions are.
    pub typed: &'a Typed,
    /// Every macro expansion, in order.
    pub expansions: &'a [MacroExpansion],
    /// The modules as parsed, if the compilation kept them.
    pub written: &'a [Written],
}

/// A library that was read, numbered for the session it was read for.
pub struct Library {
    /// What the file says about itself.
    pub header: Header,
    /// Its source files.
    pub sources: Vec<SourceFile>,
    /// Its modules.
    pub modules: Vec<Module>,
    /// Its modules as they were parsed.
    pub written: Vec<Written>,
    /// The macro expansions in it.
    pub expansions: Vec<Expansion>,
    resolved: Resolved,
    typed: Typed,
    elsewhere: Elsewhere,
    base: Offsets,
}

impl fmt::Debug for Library {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Library")
            .field("header", &self.header)
            .field("base", &self.base)
            .field("definitions", &self.resolved.defs().len())
            .finish_non_exhaustive()
    }
}

impl Library {
    /// Add the library to the session it was read for, and return its macro
    /// expansions, which the caller records.
    pub fn append_to(
        self,
        sources: &mut SourceMap,
        modules: &mut Vec<Module>,
        resolved: &mut Resolved,
        typed: &mut Typed,
    ) -> Result<Vec<Expansion>, LibraryError> {
        let files = sources.iter().len();
        let definitions = resolved.defs().len();
        if (files, definitions) != (self.base.files as usize, self.base.definitions as usize) {
            return Err(LibraryError::OtherSession);
        }
        self.sources.into_iter().for_each(|file| sources.push(file));
        modules.extend(self.modules);
        resolved.append(self.resolved);
        typed.append(self.typed);
        typed.merge(self.elsewhere);
        Ok(self.expansions)
    }
}

fn module_name(module: &Module) -> String {
    let segments: Vec<_> = module
        .path
        .segments
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    segments.join("::")
}

fn module_files(module: &Module) -> impl Iterator<Item = FileId> + '_ {
    std::iter::once(module.span.file).chain(module.derived_files.iter().copied())
}

/// How a library that uses this file refers to it.
fn outside_file(module: &Module, file: FileId, sources: &SourceMap) -> Option<OutsideFile> {
    Some(OutsideFile {
        module: module_name(module),
        hash: xxh64(sources.get(file)?.text.as_bytes()),
    })
}

/// What a library may refer to but does not declare: the rest of the session.
#[derive(Clone, Debug, Default)]
pub struct Outside {
    definitions: HashMap<PersistentDefId, DefId>,
    files: HashMap<OutsideFile, FileId>,
    /// By the call, which is in the text once for each expansion around it.
    expansions: HashMap<Span, u32>,
}

/// A name that two things have leads to neither.
fn unambiguous<K: std::hash::Hash + Eq, V>(entries: impl Iterator<Item = (K, V)>) -> HashMap<K, V> {
    let mut map: HashMap<K, Option<V>> = HashMap::new();
    for (key, value) in entries {
        map.entry(key)
            .and_modify(|known| *known = None)
            .or_insert(Some(value));
    }
    map.into_iter()
        .filter_map(|(key, value)| Some((key, value?)))
        .collect()
}

impl Outside {
    /// Everything a session has.
    pub fn of(session: &Program<'_>) -> Self {
        let Program {
            sources,
            modules,
            resolved,
            expansions,
            ..
        } = *session;
        let ids = (0..resolved.defs().len() as u32).map(DefId);
        let files = modules.iter().flat_map(|module| {
            module_files(module)
                .filter_map(|file| Some((outside_file(module, file, sources)?, file)))
        });
        Self {
            definitions: unambiguous(
                ids.filter_map(|id| Some((resolved.persistent_id(id)?.clone(), id))),
            ),
            files: unambiguous(files),
            expansions: unambiguous((expansions.iter().zip(1..)).map(|(made, n)| (made.call, n))),
        }
    }
}

/// Run where deep trees fit, as the compiler itself does.
fn with_stack<T: Send>(run: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("siox-library".into())
            .stack_size(STACK)
            .spawn_scoped(scope, run)
            .expect("start the library thread")
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// Write a library: the modules at these places in the program, with every module
/// of a name together, or all of them. Every module takes the definitions that are in
/// none along, such as the built-in types. The same input gives the same bytes.
pub fn encode(
    program: &Program<'_>,
    modules: Option<&HashSet<usize>>,
    unit: &Unit,
) -> Result<Vec<u8>, LibraryError> {
    let sections = with_stack(|| encode_sections(program, modules))?;
    assemble(unit, interface(program, modules), sections)
}

fn interface(program: &Program<'_>, chosen: Option<&HashSet<usize>>) -> Interface {
    let own: HashSet<FileId> = (program.modules.iter().enumerate())
        .filter(|(index, _)| chosen.is_none_or(|chosen| chosen.contains(index)))
        .map(|(_, module)| module.span.file)
        .collect();
    let (own, others): (Vec<_>, Vec<_>) =
        (program.written.iter()).partition(|written| own.contains(&written.module.span.file));
    let mut standard: Vec<_> = (others.into_iter())
        .filter(|written| {
            let root = written.module.path.segments.first();
            root.is_some_and(|root| matches!(root.text.as_str(), "core" | "std"))
        })
        .filter_map(|Written { module, .. }| {
            outside_file(module, module.span.file, program.sources)
        })
        .collect();
    standard.sort_by(|a, b| a.module.cmp(&b.module));
    Interface {
        modules: (own.into_iter())
            .map(|written| ModuleHead {
                name: module_name(&written.module),
                operators: written.operators.clone(),
            })
            .collect(),
        standard,
    }
}

/// The file of these sections, in the order of [`Section::ALL`].
fn assemble(
    unit: &Unit,
    interface: Interface,
    sections: Vec<Vec<u8>>,
) -> Result<Vec<u8>, LibraryError> {
    let mut contents = Vec::new();
    let mut body = Vec::new();
    for (index, (section, bytes)) in Section::ALL.into_iter().zip(sections).enumerate() {
        let used = index < Section::USED;
        contents.push(Contents {
            section,
            storage: PLAIN,
            parameters: Vec::new(),
            length: used.then_some(bytes.len() as u64),
            hash: xxh64(&bytes),
        });
        body.extend(bytes);
    }
    let mut unit = unit.clone();
    unit.cfg.sort();
    unit.cfg.dedup();
    let head = Head {
        unit,
        interface,
        kind: 0,
        contents,
    };
    let mut file = encode_head(&head)?;
    file.extend(body);
    Ok(file)
}

fn encode_head(head: &Head) -> Result<Vec<u8>, LibraryError> {
    let head = encode_plain(head)?;
    let mut file = Vec::with_capacity(PREFIX + head.len());
    file.extend(MAGIC);
    file.extend(FORMAT.to_le_bytes());
    file.extend(compiler_build().to_le_bytes());
    file.extend((head.len() as u32).to_le_bytes());
    file.extend(xxh64(&head).to_le_bytes());
    file.extend(head);
    Ok(file)
}

/// A value that refers to nothing of a session.
fn encode_plain(value: &impl Wire) -> Result<Vec<u8>, LibraryError> {
    let numbers = Numbers {
        files: Vec::new(),
        definitions: Vec::new(),
        expansions: Vec::new(),
        own_definitions: Vec::new(),
        identity: &|_| None,
        outside_file: &|_| None,
        call: &|_| None,
    };
    let mut w = Writer::new(&numbers);
    value.write(&mut w);
    Ok(w.finish()?.swap_remove(Section::Declarations as usize))
}

fn decode_plain<T: Wire>(bytes: &[u8]) -> Result<T, Damage> {
    let outside = Outside::default();
    let mut sections = [&[][..]; Section::ALL.len()];
    sections[Section::Declarations as usize] = bytes;
    let mut r = Reader::new(&sections, Offsets::default(), &outside);
    let value = T::read(&mut r)?;
    r.finish()?;
    Ok(value)
}

/// Logic tables as a file, which starts with its hash.
pub(crate) fn encode_tables(tables: &Vec<LogicTable>) -> Option<Vec<u8>> {
    let bytes = encode_plain(tables).ok()?;
    Some([&xxh64(&bytes).to_le_bytes()[..], &bytes].concat())
}

/// The tables in such a file, if it is whole.
pub(crate) fn decode_tables(file: &[u8]) -> Option<Vec<LogicTable>> {
    let (hash, bytes) = file.split_first_chunk()?;
    let whole = xxh64(bytes) == u64::from_le_bytes(*hash);
    whole.then(|| decode_plain(bytes).ok())?
}

fn encode_sections(
    program: &Program<'_>,
    chosen: Option<&HashSet<usize>>,
) -> Result<Vec<Vec<u8>>, LibraryError> {
    let Program {
        sources,
        modules,
        resolved,
        typed,
        expansions,
        written,
    } = *program;
    let own_module = |index: usize| chosen.is_none_or(|chosen| chosen.contains(&index));
    let own_modules = || {
        modules
            .iter()
            .enumerate()
            .filter(|(index, _)| own_module(*index))
            .map(|(_, module)| module)
    };
    let names: HashSet<String> = own_modules().map(module_name).collect();
    let files: HashSet<FileId> = own_modules().flat_map(module_files).collect();
    let (files, own_files) = renumber(
        (0..sources.iter().len() as u32)
            .map(|file| chosen.is_none() || files.contains(&FileId(file))),
    );
    // A call written in an own file, or in what such a call made.
    let mut made: Vec<bool> = Vec::with_capacity(expansions.len());
    for MacroExpansion { call, .. } in expansions {
        made.push(match call.expansion {
            0 => own_number(&files, call.file.0).is_some(),
            outer => made.get(outer as usize - 1).copied().unwrap_or(false),
        });
    }
    let (expansion_numbers, own_expansions) = renumber(made.into_iter());
    let every = chosen.is_none_or(|chosen| chosen.len() == modules.len());
    let (definitions, own_definitions) = renumber(resolved.defs().iter().map(|definition| {
        (definition.module.as_ref()).map_or(every, |module| names.contains(module))
    }));
    let outside: HashMap<FileId, &Module> = modules
        .iter()
        .flat_map(|module| module_files(module).map(move |file| (file, module)))
        .collect();
    let numbers = Numbers {
        files,
        definitions,
        expansions: expansion_numbers,
        own_definitions,
        identity: &|id| resolved.persistent_id(id).cloned(),
        outside_file: &|file| outside_file(outside.get(&file)?, file, sources),
        call: &|made| Some(expansions.get(made as usize - 1)?.call),
    };
    let mut w = Writer::new(&numbers);
    own_files.len().write(&mut w);
    numbers.own_definitions.len().write(&mut w);
    own_expansions.len().write(&mut w);
    w.within(Section::Sources, |w| {
        for file in &own_files {
            if let Some(file) = sources.get(FileId(*file)) {
                file.write(w);
            }
        }
    });
    w.within(Section::Macros, |w| {
        for own in &own_expansions {
            let MacroExpansion { name, call, .. } = &expansions[*own as usize];
            name.write(w);
            call.write(w);
        }
    });
    own_modules().count().write(&mut w);
    own_modules().for_each(|module| module.write(&mut w));
    resolved.write_own(&mut w);
    w.within(Section::Bodies, |w| {
        typed.write_own(w);
        typed.elsewhere(&numbers).write(w);
    });
    w.within(Section::Written, |w| {
        let own =
            |written: &&Written| own_number(&numbers.files, written.module.span.file.0).is_some();
        written.iter().filter(own).count().write(w);
        (written.iter().filter(own)).for_each(|written| written.write(w));
    });
    w.finish()
}

fn fixed<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], LibraryError> {
    let (first, rest) = bytes
        .split_first_chunk::<N>()
        .ok_or(LibraryError::Damaged(Damage::Cut))?;
    *bytes = rest;
    Ok(*first)
}

/// The hash that others know a library by, from the start of its file: enough to pass
/// over a file that is not the one looked for.
pub(crate) fn listed_hash(start: &[u8; PREFIX]) -> Option<u64> {
    start.strip_prefix(MAGIC)?;
    Some(u64::from_le_bytes(*start.last_chunk()?))
}

/// Read what a file says about itself, and give the bytes of its sections.
fn read_head(bytes: &[u8]) -> Result<(Header, &[u8]), LibraryError> {
    let mut rest = bytes.strip_prefix(MAGIC).ok_or(LibraryError::NotALibrary)?;
    let format = u32::from_le_bytes(fixed(&mut rest)?);
    if format != FORMAT {
        return Err(LibraryError::Format(format));
    }
    let build = u64::from_le_bytes(fixed(&mut rest)?);
    if build != compiler_build() {
        return Err(LibraryError::Compiler(build));
    }
    let length = u32::from_le_bytes(fixed(&mut rest)?) as usize;
    let hash = u64::from_le_bytes(fixed(&mut rest)?);
    let (head, body) = rest
        .split_at_checked(length)
        .ok_or(LibraryError::Damaged(Damage::Cut))?;
    if xxh64(head) != hash {
        return Err(LibraryError::Damaged(Damage::Hash));
    }
    let Head {
        unit,
        interface,
        kind,
        contents,
    } = decode_plain(head)?;
    let listed = contents.iter().map(|entry| entry.section);
    if kind != 0 || !listed.eq(Section::ALL) {
        return Err(LibraryError::Damaged(Damage::Contents));
    }
    let header = Header {
        unit,
        interface,
        contents,
        hash,
    };
    Ok((header, body))
}

/// XXH64, the hash the files use.
pub(crate) fn hash(bytes: &[u8]) -> u64 {
    xxh64(bytes)
}

/// What a file says about itself, for a build tool. Checks the head only.
pub fn header(bytes: &[u8]) -> Result<Header, LibraryError> {
    read_head(bytes).map(|(header, _)| header)
}

impl Header {
    fn check(&self, expected: &Expected<'_>) -> Result<(), LibraryError> {
        let Unit {
            identity,
            target,
            cfg,
            dependencies,
        } = &self.unit;
        if target != expected.target {
            return Err(LibraryError::Target(target.clone()));
        }
        if let Some(wanted) = expected.cfg {
            let mut wanted = wanted.to_vec();
            wanted.sort();
            wanted.dedup();
            if *cfg != wanted {
                return Err(LibraryError::Cfg(cfg.clone()));
            }
        }
        if expected.identity.is_some_and(|wanted| wanted != identity) {
            return Err(LibraryError::Identity(identity.clone()));
        }
        for dependency in dependencies {
            let mut known = expected
                .dependencies
                .iter()
                .filter(|known| known.identity == dependency.identity)
                .peekable();
            if known.peek().is_none() {
                return Err(LibraryError::MissingDependency(dependency.identity.clone()));
            }
            if !known.any(|known| known.hash == dependency.hash) {
                return Err(LibraryError::ChangedDependency(dependency.identity.clone()));
            }
        }
        Ok(())
    }

    /// The sections this compiler reads, whole and unchanged.
    fn sections<'a>(&self, mut body: &'a [u8]) -> Result<Vec<&'a [u8]>, LibraryError> {
        let mut sections = Vec::new();
        for (index, entry) in self.contents.iter().enumerate() {
            let length = usize::try_from(entry.length.unwrap_or(0));
            let (bytes, rest) = length
                .ok()
                .and_then(|length| body.split_at_checked(length))
                .ok_or(LibraryError::Damaged(Damage::Cut))?;
            body = rest;
            if index >= Section::USED {
                // Something for a later compiler; nothing here reads it.
                sections.push(&[][..]);
                continue;
            }
            if entry.length.is_none() {
                return Err(LibraryError::LeftOut(entry.section));
            }
            if entry.storage != PLAIN {
                return Err(LibraryError::Storage(entry.section, entry.storage));
            }
            if xxh64(bytes) != entry.hash {
                return Err(LibraryError::Damaged(Damage::Hash));
            }
            sections.push(bytes);
        }
        if !body.is_empty() {
            return Err(LibraryError::Damaged(Damage::Rest));
        }
        Ok(sections)
    }
}

/// Read a library for a session that has `base` of everything already, and
/// `outside` of what the library refers to.
///
/// Never panics on any input, and takes memory in proportion to it.
pub fn decode(
    bytes: &[u8],
    expected: &Expected<'_>,
    base: Offsets,
    outside: &Outside,
) -> Result<Library, LibraryError> {
    let (header, body) = read_head(bytes)?;
    header.check(expected)?;
    let sections = header.sections(body)?;
    with_stack(|| {
        let mut r = Reader::new(&sections, base, outside);
        match decode_sections(&mut r) {
            Ok((sources, expansions, modules, resolved, (typed, elsewhere), written)) => {
                Ok(Library {
                    header,
                    sources,
                    modules,
                    written,
                    expansions,
                    resolved,
                    typed,
                    elsewhere,
                    base,
                })
            }
            Err(damage) => Err(r.missing.take().unwrap_or(LibraryError::Damaged(damage))),
        }
    })
}

type Parts = (
    Vec<SourceFile>,
    Vec<Expansion>,
    Vec<Module>,
    Resolved,
    (Typed, Elsewhere),
    Vec<Written>,
);

fn decode_sections(r: &mut Reader<'_>) -> Result<Parts, Damage> {
    let count = r.counts()?;
    let sources = r.within(Section::Sources, |r| {
        (0..count.files).map(|_| Wire::read(r)).collect()
    })?;
    let expansions = r.within(Section::Macros, |r| {
        (0..count.expansions).map(|_| Wire::read(r)).collect()
    })?;
    let modules = Wire::read(r)?;
    let resolved = Resolved::read_own(r)?;
    if resolved.defs().len() != count.definitions as usize {
        return Err(Damage::Length);
    }
    let typed = r.within(Section::Bodies, |r| {
        Ok((Typed::read_own(r)?, Elsewhere::read(r)?))
    })?;
    let written = r.within(Section::Written, Wire::read)?;
    r.finish()?;
    Ok((sources, expansions, modules, resolved, typed, written))
}
