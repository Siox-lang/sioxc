//! Why a compiled library cannot be written or read.

use std::fmt;
use std::path::PathBuf;

use super::{compiler_build, OutsideFile, Section};
use crate::diag::Span;
use crate::resolve::{CrateIdentity, DefId, DefinitionPath, PersistentDefId};

/// What is wrong with a file that is not as it was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Damage {
    /// It ends too early.
    Cut,
    /// Its hash is another one.
    Hash,
    /// Bytes are left after everything was read.
    Rest,
    /// The table of contents is not one.
    Contents,
    /// A list is longer than the file.
    Length,
    /// A number is out of its range.
    Number,
    /// Text is not UTF-8, or was never written.
    Text,
    /// A type was never written.
    Type,
    /// There is no such variant.
    Tag,
    /// It nests too deep.
    Depth,
    /// A table has two entries for one key.
    Twice,
    /// There is no such source file.
    File,
    /// There is no such definition.
    Definition,
    /// There is no such macro expansion.
    Expansion,
    /// It refers to something the session does not have; the reader says what.
    Outside,
}

impl fmt::Display for Damage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cut => "it ends too early",
            Self::Hash => "its hash does not match",
            Self::Rest => "it has bytes that belong to nothing",
            Self::Contents => "its table of contents is wrong",
            Self::Length => "a list is longer than the file",
            Self::Number => "a number is out of range",
            Self::Text => "a text is wrong",
            Self::Type => "a type is missing",
            Self::Tag => "a variant is unknown",
            Self::Depth => "it nests too deep",
            Self::Twice => "a table has an entry twice",
            Self::File => "a source file is missing",
            Self::Definition => "a definition is missing",
            Self::Expansion => "a macro expansion is missing",
            Self::Outside => "it refers to something unknown",
        })
    }
}

/// Why a library cannot be read (first) or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LibraryError {
    /// The file is something else.
    NotALibrary,
    /// The head has another layout, of this number.
    Format(u32),
    /// Another compiler build wrote it, this one.
    Compiler(u64),
    /// It was compiled for this target.
    Target(String),
    /// It was compiled with these options.
    Cfg(Vec<String>),
    /// It is this library.
    Identity(CrateIdentity),
    /// It was compiled with a library that the build does not have.
    MissingDependency(CrateIdentity),
    /// It was compiled with another build of this library.
    ChangedDependency(CrateIdentity),
    /// It was written without a section that is needed.
    LeftOut(Section),
    /// A section is stored in a way this compiler does not know.
    Storage(Section, u8),
    /// It is not as it was written.
    Damaged(Damage),
    /// It uses a definition that the session does not have, or has twice.
    MissingDefinition(Box<PersistentDefId>),
    /// It uses a source file that the session does not have, or has twice.
    MissingFile(OutsideFile),
    /// It uses a macro expansion that the session does not have: this call's.
    MissingExpansion(Span),
    /// The session changed since the library was read for it.
    OtherSession,

    /// Writing: a tree nests too deep.
    TooDeep,
    /// Writing: a definition of another library has no persistent identity.
    NoIdentity(DefId),
    /// Writing: a place is in a file that belongs to no module.
    UnknownFile,
    /// Writing: a place is in a macro expansion that was not recorded.
    UnknownExpansion,
    /// Writing: a path is not text.
    PathText(PathBuf),
}

impl From<Damage> for LibraryError {
    fn from(damage: Damage) -> Self {
        Self::Damaged(damage)
    }
}

/// `name`, or `name (metadata)`.
struct Crate<'a>(&'a CrateIdentity);

impl fmt::Display for Crate<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let CrateIdentity { name, metadata } = self.0;
        write!(f, "`{name}`")?;
        if !metadata.is_empty() {
            write!(f, " ({metadata})")?;
        }
        Ok(())
    }
}

struct Definition<'a>(&'a DefinitionPath);

impl fmt::Display for Definition<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            DefinitionPath::Named {
                module,
                name,
                parent: None,
                ..
            } => write!(f, "`{module}::{name}`"),
            DefinitionPath::Named {
                name,
                parent: Some(parent),
                ..
            } => write!(f, "`{name}` of {}", Definition(parent)),
            DefinitionPath::Implementation {
                module,
                disambiguator,
            } => write!(f, "impl {} of `{module}`", disambiguator + 1),
            DefinitionPath::AnonymousProcess {
                implementation,
                index,
            } => write!(f, "process {} of {}", index + 1, Definition(implementation)),
            DefinitionPath::GenericParameter { owner, index } => {
                write!(f, "parameter {} of {}", index + 1, Definition(owner))
            }
        }
    }
}

impl fmt::Display for LibraryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotALibrary => write!(f, "this is not a compiled siox library"),
            Self::Format(format) => write!(
                f,
                "the library has format {format}, which this compiler does not read; rebuild it"
            ),
            Self::Compiler(build) => write!(
                f,
                "the library was written by another compiler ({build:016x}, this is \
                 {:016x}); rebuild it",
                compiler_build()
            ),
            Self::Target(target) => write!(f, "the library was compiled for `{target}`"),
            Self::Cfg(options) if options.is_empty() => {
                write!(f, "the library was compiled without `--cfg` options")
            }
            Self::Cfg(options) => write!(
                f,
                "the library was compiled with other options: --cfg {}",
                options.join(" --cfg ")
            ),
            Self::Identity(identity) => write!(f, "the file holds library {}", Crate(identity)),
            Self::MissingDependency(identity) => write!(
                f,
                "the library was compiled with {}, which this build does not have",
                Crate(identity)
            ),
            Self::ChangedDependency(identity) => write!(
                f,
                "the library was compiled with another build of {}; rebuild it",
                Crate(identity)
            ),
            Self::LeftOut(section) => write!(
                f,
                "the library was written without its {}",
                section.describe()
            ),
            Self::Storage(section, storage) => write!(
                f,
                "the {} of the library are stored in a way this compiler does not know \
                 ({storage})",
                section.describe()
            ),
            Self::Damaged(damage) => write!(f, "the library is damaged: {damage}"),
            Self::MissingDefinition(identity) => write!(
                f,
                "the library uses {} of {}, which this build does not have",
                Definition(&identity.path),
                Crate(&identity.crate_identity)
            ),
            Self::MissingFile(file) => write!(
                f,
                "the library was compiled with another source of module `{}`",
                file.module
            ),
            Self::MissingExpansion(_) => {
                write!(
                    f,
                    "the library was compiled with other macro calls in its libraries"
                )
            }
            Self::OtherSession => write!(f, "the library was read for another session"),
            Self::TooDeep => write!(f, "an expression or block nests too deep for a library"),
            Self::NoIdentity(id) => write!(
                f,
                "definition {} of another library has no name that lasts",
                id.0
            ),
            Self::UnknownFile => write!(f, "a source file belongs to no module"),
            Self::UnknownExpansion => write!(f, "a macro expansion was not recorded"),
            Self::PathText(path) => write!(f, "the path {} is not text", path.display()),
        }
    }
}

impl std::error::Error for LibraryError {}

impl Section {
    /// Its contents, for a message.
    fn describe(self) -> &'static str {
        match self {
            Self::Declarations => "declarations",
            Self::Bodies => "bodies",
            Self::Sources => "sources",
            Self::Macros => "macros",
            Self::Written => "modules as written",
            Self::Private => "private declarations",
            Self::Constants => "constants",
            Self::Code => "machine code",
        }
    }
}
