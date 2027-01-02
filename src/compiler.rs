//! Stable embedding boundary for the siox compiler.
//!
//! [`Compiler`] owns configuration shared by repeated compilations (currently
//! the standard-library root). A [`CompileRequest`] names one source input and
//! one artifact. [`Compilation`] retains diagnostics and every successfully
//! completed phase product, allowing editors to inspect a failed compilation
//! without recreating the pipeline or scraping command-line output.
//!
//! The embedding API never prints and never executes generated artifacts.
//! `sioxc` is a thin command-line adapter over this module.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::diag::{Diagnostic, DiagnosticSink, FileId, SourceMap, Span};
use crate::elab::Hierarchy;
use crate::ir::logic_tables::LogicTables;
use crate::ir::Design;
use crate::resolve::declarations::DeclarationIndex;
use crate::resolve::{DefId, Resolved};
use crate::syntax::ast::{Item, Module};
use crate::syntax::token::{Token, TokenKind};
use crate::syntax::{lexer::Lexer, parser, pretty};
use crate::testbench::TestPlan;
use crate::types::Typed;
use standard::Standard;

mod toolchain;
pub use toolchain::ToolchainInfo;
mod dep_info;
mod libraries;
mod module_inputs;
mod standard;
pub use libraries::Extern;
pub use module_inputs::ModuleSource;
pub use standard::cache_directory;

#[cfg(feature = "llvm")]
#[path = "driver/build.rs"]
mod build;

/// Source presented to the compiler.
///
/// An in-memory input still has a path. Editors should use the document's real
/// path so relative compile-time fixture reads and default artifact names have
/// the same meaning as a disk compilation.
#[derive(Clone, Debug)]
pub enum SourceInput {
    /// Read the source from disk at this path.
    Path(PathBuf),
    /// Compile text held in memory, such as an editor's unsaved buffer.
    Memory {
        /// The path the buffer stands for. Relative compile-time reads and
        /// default artifact names resolve against it.
        path: PathBuf,
        /// The buffer's contents.
        text: String,
    },
}

impl SourceInput {
    /// An input read from `path` on disk.
    pub fn path(path: impl Into<PathBuf>) -> Self {
        Self::Path(path.into())
    }

    /// An in-memory input standing for `path`.
    pub fn memory(path: impl Into<PathBuf>, text: impl Into<String>) -> Self {
        Self::Memory {
            path: path.into(),
            text: text.into(),
        }
    }

    /// The path this input is known by, whichever form it takes.
    pub fn name(&self) -> &Path {
        match self {
            Self::Path(path) | Self::Memory { path, .. } => path,
        }
    }

    /// The source text, read from disk or taken from the in-memory buffer.
    /// A directory is rejected here rather than producing a confusing parse error.
    fn read(&self) -> Result<String, CompileFailure> {
        match self {
            Self::Path(path) => {
                if path.is_dir() {
                    return Err(CompileFailure::new(
                        FailureKind::Input,
                        format!(
                            "{} is a directory; expected one .siox source file",
                            path.display()
                        ),
                    ));
                }
                std::fs::read_to_string(path).map_err(|error| {
                    CompileFailure::new(
                        FailureKind::Input,
                        format!("cannot read {}: {error}", path.display()),
                    )
                })
            }
            Self::Memory { text, .. } => Ok(text.clone()),
        }
    }
}

/// The product requested from one compiler invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Emit {
    /// Parse, resolve, type-check, elaborate all analyzable entities, and run
    /// structural IR diagnostics without retaining a textual artifact.
    Metadata,
    /// Names of canonical enabled std tests, one qualified name per line.
    /// Type checking and hierarchy planning run, but no native code is emitted.
    TestPlan,
    /// Canonical source reconstructed from the entry AST.
    Source,
    /// Entry-file lexer tokens.
    Tokens,
    /// Debug representation of the entry AST.
    Ast,
    /// Canonical source of the entry module after macro expansion.
    Expanded,
    /// Elaborated structural or explicitly selected instance tree.
    Tree,
    /// Normalized digital IR.
    Ir,
    /// Which assignments of the tests can run as one block without a process
    /// being able to tell, and what keeps the others apart.
    Groups,
    /// LLVM textual IR.
    LlvmIr,
    /// Native object exposing the `sx_*` design ABI.
    Object {
        /// Which uninstantiated structural root to compile. `None` picks the
        /// only root, and is an error when several exist.
        top: Option<String>,
    },
    /// Standalone native executable containing all `#[test]` entities.
    TestExecutable,
    /// A library with which another simulator hosts one entity, and beside it
    /// the VHDL entity and the Verilog module that stand for it there.
    Outside {
        /// The entity, which may be left out if only one has ports.
        top: Option<String>,
    },
    /// An executable that simulates one entity, driven by the libraries it is
    /// given to load, such as cocotb's.
    Simulator {
        /// The entity, which may be left out if only one has ports.
        top: Option<String>,
    },
}

impl Emit {
    /// Emit an object for the design's single structural root.
    pub fn object() -> Self {
        Self::Object { top: None }
    }
}

/// One complete compiler request.
#[derive(Clone, Debug)]
pub struct CompileRequest {
    /// The source to compile.
    pub input: SourceInput,
    /// Which product to produce.
    pub emit: Emit,
    /// Required destination override for file artifacts. Textual artifacts are
    /// returned in memory and ignore this field.
    pub output: Option<PathBuf>,
    /// Optional Make-format source-dependency sidecar, written only on success.
    /// Requires disk input and a metadata, object or native test compilation.
    pub dependency_info: Option<PathBuf>,
    /// Emit source DWARF directly from Process IR and disable LLVM optimization.
    pub debug: bool,
    /// Lint levels from the command line (`-A`/`-W`/`-D`/`-F`), in the order
    /// given; later entries override earlier ones, and source directives
    /// override both unless a level is `forbid`.
    pub lints: Vec<(crate::diag::lints::Level, String)>,
    /// Object files and libraries linked into a test executable, as given:
    /// the C side of its `extern "C"` declarations. Other artifacts are not
    /// linked and ignore it.
    pub link: Vec<PathBuf>,
    /// Explicit source modules supplied by the caller, loaded only when used.
    /// Package discovery and version selection belong to the project tool.
    pub module_sources: Vec<ModuleSource>,
    /// Compiled libraries the program uses.
    pub libraries: Vec<Extern>,
    /// Where the libraries that those were compiled with are, found by identity and
    /// hash.
    pub library_directories: Vec<PathBuf>,
    /// Source modules whose tests may become roots. None retains all tests.
    /// Selection follows the owning module, including expanded declarations.
    pub test_sources: Option<Vec<PathBuf>>,
    /// Explicit semantic compilation-unit identity, not a package/version resolver.
    pub crate_identity: Option<crate::resolve::CrateIdentity>,
    /// The name of the entry's root module, whatever its file declares, as rustc's
    /// `--crate-name`: two versions of a library are two modules of a program.
    pub root_name: Option<String>,
    /// Where to write the compiled library as well, when an object is emitted.
    pub library_output: Option<PathBuf>,
    /// Conditional-compilation options, as rustc's `--cfg` takes them
    /// (`feature="fast"`), added to the host's `--print cfg` facts.
    pub cfg: Vec<String>,
    /// Compile a library, as rustc's `--crate-type lib`: an object needs no
    /// single top, and holds every structural root (possibly none).
    pub library: bool,
    /// How many partitions of a native test executable LLVM optimizes and
    /// compiles in parallel, as rustc's `-C codegen-units`. `None` uses the
    /// host's threads, at most 4; `Some(1)` is serial. A single object or a
    /// debug build is one unit.
    pub codegen_units: Option<usize>,
    /// Build the design a test executable runs, `#[test]` entities and all,
    /// and emit it as `emit` asks: `--test --emit ir` prints the testbench's
    /// Process IR. A test executable or test plan builds it regardless.
    pub tests: bool,
    /// Which functions native code calls and which it runs in place.
    pub calls: crate::ir::Calls,
    /// Run assignments as one process where no process can tell.
    pub groups: bool,
    /// Keep every module as it was parsed, for a compiled library.
    pub keep_written: bool,
    /// Check `core` and `std` before the program, as a unit of their own.
    pub separate_units: bool,
}

impl CompileRequest {
    /// A request for `emit` from `input`, with no output override and
    /// debug info off.
    pub fn new(input: SourceInput, emit: Emit) -> Self {
        Self {
            input,
            emit,
            output: None,
            dependency_info: None,
            debug: false,
            lints: Vec::new(),
            link: Vec::new(),
            module_sources: Vec::new(),
            libraries: Vec::new(),
            library_directories: Vec::new(),
            test_sources: None,
            crate_identity: None,
            root_name: None,
            library_output: None,
            cfg: Vec::new(),
            library: false,
            codegen_units: None,
            tests: false,
            calls: Default::default(),
            groups: true,
            keep_written: false,
            separate_units: false,
        }
    }

    /// Compile a test executable as up to `units` function partitions in
    /// parallel.
    pub fn with_codegen_units(mut self, units: usize) -> Self {
        self.codegen_units = Some(units.max(1));
        self
    }

    /// Call functions, or run them in place, by `calls`.
    pub fn with_calls(mut self, calls: crate::ir::Calls) -> Self {
        self.calls = calls;
        self
    }

    /// Whether assignments may run as one process.
    pub fn with_groups(mut self, groups: bool) -> Self {
        self.groups = groups;
        self
    }

    /// Build the design a test executable runs, whatever is emitted.
    pub fn with_tests(mut self, tests: bool) -> Self {
        self.tests = tests;
        self
    }

    /// Check `core` and `std` before the program instead of with it, as a build that
    /// reads compiled libraries does. The result is the same.
    pub fn with_separate_units(mut self, separate: bool) -> Self {
        self.separate_units = separate;
        self
    }

    /// Keep [`Compilation::written`].
    pub fn with_written(mut self, keep: bool) -> Self {
        self.keep_written = keep;
        self
    }

    /// Whether the `#[test]` entities are the roots, under `cfg(test)`.
    fn builds_tests(&self) -> bool {
        self.tests
            || matches!(
                self.emit,
                Emit::TestExecutable | Emit::TestPlan | Emit::Groups
            )
    }

    /// Compile a library (`--crate-type lib`): no single top is required.
    pub fn with_library(mut self, library: bool) -> Self {
        self.library = library;
        self
    }

    /// Set conditional-compilation options (`feature="fast"`, `name`), as
    /// rustc's `--cfg` does.
    pub fn with_cfg(mut self, options: impl IntoIterator<Item = String>) -> Self {
        self.cfg.extend(options);
        self
    }

    /// Link these object files or libraries into a test executable.
    pub fn with_link(mut self, link: Vec<PathBuf>) -> Self {
        self.link = link;
        self
    }

    /// Build for a debugger: siox line mapping and no optimization.
    pub fn with_debug(mut self, debug: bool) -> Self {
        self.debug = debug;
        self
    }

    /// Set the destination path for a file artifact.
    pub fn with_output(mut self, path: impl Into<PathBuf>) -> Self {
        self.output = Some(path.into());
        self
    }

    /// Write the compiled library too, beside an object.
    pub fn with_library_output(mut self, path: impl Into<PathBuf>) -> Self {
        self.library_output = Some(path.into());
        self
    }

    /// Call the entry's root module `name`, whatever its file declares.
    pub fn with_root_name(mut self, name: impl Into<String>) -> Self {
        self.root_name = Some(name.into());
        self
    }

    /// The file that the compiled library is written to.
    fn library_file(&self) -> Option<&Path> {
        match self.emit {
            Emit::Metadata => self.output.as_deref(),
            Emit::Object { .. } => self.library_output.as_deref(),
            _ => None,
        }
    }

    /// Track the exact source inputs of this compilation in a Make-format sidecar.
    pub fn with_dependency_info(mut self, path: impl Into<PathBuf>) -> Self {
        self.dependency_info = Some(path.into());
        self
    }

    /// Set lint levels for the whole compilation, as rustc's `-A`/`-W`/`-D`/
    /// `-F` do, in order (`[(Deny, "warnings")]` is `-D warnings`).
    pub fn with_lint_levels(mut self, lints: Vec<(crate::diag::lints::Level, String)>) -> Self {
        self.lints = lints;
        self
    }

    /// Supply exact source inputs for dependency modules. Their names must
    /// match their source declarations; core/std cannot be overridden.
    pub fn with_module_sources(mut self, modules: impl IntoIterator<Item = ModuleSource>) -> Self {
        self.module_sources.extend(modules);
        self
    }

    /// Use compiled libraries, and find theirs in `directories`.
    pub fn with_libraries(
        mut self,
        libraries: impl IntoIterator<Item = Extern>,
        directories: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        self.libraries.extend(libraries);
        self.library_directories.extend(directories);
        self
    }

    /// Set the semantic identity used by persistent declaration keys.
    pub fn with_crate_identity(mut self, identity: crate::resolve::CrateIdentity) -> Self {
        self.crate_identity = Some(identity);
        self
    }

    /// Restrict test planning/compilation to tests owned by these source modules.
    pub fn with_test_sources(mut self, sources: impl IntoIterator<Item = PathBuf>) -> Self {
        self.test_sources = Some(sources.into_iter().collect());
        self
    }
}

/// A successfully materialized artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Artifact {
    /// A textual product returned in memory, such as an IR or AST dump.
    Text(String),
    /// A product written to disk.
    File {
        /// What kind of file was written.
        kind: FileArtifact,
        /// Where it was written.
        path: PathBuf,
    },
}

/// Which kind of file a [`Artifact::File`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileArtifact {
    /// A native object exposing the `sx_*` design ABI.
    Object,
    /// A self-contained executable that runs the design's `#[test]` entities.
    TestExecutable,
    /// A library that a simulator loads to host an entity.
    Plugin,
    /// An executable that simulates an entity which tools drive.
    Simulator,
    /// The record of a successful check (`--emit metadata`), like rustc's
    /// `.rmeta`: build tools key check freshness on it.
    Metadata,
}

impl FileArtifact {
    /// Default output for this artifact, shared by compilation and CLI queries.
    pub fn default_path(self, input: &Path) -> PathBuf {
        input.with_extension(match self {
            Self::Object => "o",
            Self::TestExecutable => "test",
            Self::Plugin => "so",
            Self::Simulator => "sim",
            Self::Metadata => "smeta",
        })
    }
}

/// Non-language failure category. Source-language failures are ordinary
/// structured diagnostics in [`Compilation::diagnostics`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    /// The source could not be read at all.
    Input,
    /// A requested output is invalid, conflicts with an input, or cannot be written.
    Output,
    /// The request did not name a workable root — none exist, or several do
    /// and none was chosen.
    Selection,
    /// Lowered IR failed a structural invariant, which is a compiler bug
    /// rather than a fault in the source.
    Validation,
    /// Code generation, the C compiler, or the linker failed.
    Backend,
}

/// A non-language failure: why the pipeline could not finish, as opposed to
/// what was wrong with the program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileFailure {
    /// Which stage-independent category the failure falls into.
    pub kind: FailureKind,
    /// Human-readable explanation.
    pub message: String,
}

impl CompileFailure {
    /// A failure of `kind` carrying `message`.
    fn new(kind: FailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for CompileFailure {
    /// Render as just the message, so `?` and `unwrap` read naturally.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CompileFailure {}

/// Counts from completed phases. These are presentation-neutral and let a CLI
/// or build tool report progress without parsing compiler text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompilationStats {
    /// Top-level items in the entry file.
    pub entry_items: usize,
    /// Modules loaded, entry file and standard library together.
    pub modules: usize,
    /// Definitions produced by resolution; `None` if it did not run.
    pub definitions: Option<usize>,
    /// Instances in the elaborated hierarchy; `None` if elaboration did not
    /// run.
    pub instances: Option<usize>,
    /// Uninstantiated structural roots found.
    pub roots: Option<usize>,
    /// Signals in the lowered design; `None` if lowering did not run.
    pub signals: Option<usize>,
    /// Processes in the lowered design.
    pub processes: Option<usize>,
}

/// Result of one request, including useful partial products on failure.
pub struct Compilation {
    /// Every file the compilation loaded, so spans can be rendered.
    pub sources: SourceMap,
    /// The entry file's id within [`Compilation::sources`].
    pub entry_file: Option<FileId>,
    /// The entry file's tokens, retained even when later stages fail.
    pub entry_tokens: Vec<Token>,
    /// Parsed modules, entry file first. Parsing is best-effort, so this can
    /// hold a partial tree alongside error diagnostics.
    pub modules: Vec<Module>,
    /// Resolution output; `None` if resolution did not run.
    pub resolved: Option<Resolved>,
    /// Type-checking output; `None` if it did not run.
    pub typed: Option<Typed>,
    /// The elaborated instance hierarchy; `None` if elaboration did not run.
    pub hierarchy: Option<Hierarchy>,
    /// Resolved native tests bound to their elaborated hierarchy roots.
    /// Present only when compiling a test executable.
    pub test_plan: Option<TestPlan>,
    /// The lowered digital IR; `None` if lowering did not run.
    pub design: Option<Design>,
    /// Every diagnostic emitted, at any severity.
    pub diagnostics: DiagnosticSink,
    /// The requested product, when it was produced.
    pub artifact: Option<Artifact>,
    /// Successfully written dependency sidecar, if one was requested.
    pub dependency_info: Option<PathBuf>,
    /// Why the pipeline stopped, for failures that are not source-language
    /// diagnostics.
    pub failure: Option<CompileFailure>,
    /// Tracked native link files, child tools and configurations, excluding embedded objects.
    pub native_link_inputs: Vec<PathBuf>,
    /// Counts from the phases that completed.
    pub stats: CompilationStats,
    /// Every macro call expanded, in expansion order, for editor views that
    /// tell generated code from handwritten source.
    pub macro_expansions: Vec<crate::syntax::macros::MacroExpansion>,
    /// Every module as it was parsed, if the request keeps them.
    pub written: Vec<crate::library::Written>,
    /// Every compiled library that was read.
    pub libraries: Vec<PathBuf>,
    /// The files those hold. Nothing was read from where they were.
    library_files: HashSet<FileId>,
}

impl Compilation {
    /// A compilation with nothing completed yet. Every phase product starts
    /// absent and is filled in as its stage succeeds.
    fn empty() -> Self {
        Self {
            sources: SourceMap::new(),
            entry_file: None,
            entry_tokens: Vec::new(),
            modules: Vec::new(),
            resolved: None,
            typed: None,
            hierarchy: None,
            test_plan: None,
            design: None,
            diagnostics: DiagnosticSink::new(),
            artifact: None,
            dependency_info: None,
            failure: None,
            native_link_inputs: Vec::new(),
            stats: CompilationStats::default(),
            macro_expansions: Vec::new(),
            written: Vec::new(),
            libraries: Vec::new(),
            library_files: HashSet::new(),
        }
    }

    /// Whether an artifact can be trusted: no failure, and no error-severity
    /// diagnostic.
    pub fn succeeded(&self) -> bool {
        self.failure.is_none() && !self.diagnostics.has_errors()
    }

    /// The entry file's parsed module, if parsing produced one.
    pub fn entry(&self) -> Option<&Module> {
        self.modules.first()
    }

    /// Every diagnostic emitted, in emission order.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        self.diagnostics.diagnostics()
    }

    /// Render diagnostics in the same compact form used by `sioxc`.
    /// Structured consumers should read [`Self::diagnostics`] instead.
    pub fn render_diagnostics(&self) -> String {
        let mut out = String::new();
        for diagnostic in self.diagnostics() {
            out.push_str(&diagnostic.render(&self.sources));
        }
        out
    }

    /// Newline-delimited JSON diagnostics, including non-language failures.
    /// Artifacts and progress messages are not part of this stream.
    pub fn render_diagnostics_json(&self) -> String {
        let mut out = String::new();
        for diagnostic in self.diagnostics() {
            let _ = writeln!(out, "{}", diagnostic.render_json(&self.sources));
        }
        if let Some(failure) = &self.failure {
            let diagnostic = Diagnostic::error(failure.to_string());
            let _ = writeln!(out, "{}", diagnostic.render_json(&self.sources));
        }
        out
    }
}

/// Stack for the compiler thread. Like rustc, compile on a thread with room;
/// only the pages actually touched are committed.
pub const COMPILER_STACK: usize = 1 << 30;

/// Reusable compiler configuration. It is intentionally backend-neutral when
/// the crate is built without the `llvm` feature.
#[derive(Clone, Debug)]
pub struct Compiler {
    /// Directory `std::` imports resolve against.
    std_root: PathBuf,
    /// Where `core` and `std` are kept as they were checked.
    std_cache: Option<PathBuf>,
}

impl Compiler {
    /// A compiler resolving `std::` imports under `std_root`.
    pub fn new(std_root: impl Into<PathBuf>) -> Self {
        Self {
            std_root: std_root.into(),
            std_cache: None,
        }
    }

    /// Check `core` and `std` once, and keep the result in this directory, which is
    /// made when it is needed. Any number of compilers can share it.
    pub fn with_std_cache(mut self, directory: impl Into<PathBuf>) -> Self {
        self.std_cache = Some(directory.into());
        self
    }

    /// The standard-library root this compiler resolves `std::` against.
    pub fn std_root(&self) -> &Path {
        &self.std_root
    }

    /// Run the requested pipeline. No output is printed and generated
    /// executables are never run.
    ///
    /// Lowering and codegen recurse along value chains, one level per link,
    /// so the pipeline runs on its own thread with [`COMPILER_STACK`]: an
    /// embedder's thread (a 2 MiB test thread) overflowed on `float::sqrt`.
    pub fn compile(&self, request: CompileRequest) -> Compilation {
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .name("siox-compile".into())
                .stack_size(COMPILER_STACK)
                .spawn_scoped(scope, || self.compile_here(request))
                .expect("start the compiler thread")
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    }

    fn compile_here(&self, request: CompileRequest) -> Compilation {
        let Some(path) = request.dependency_info.clone() else {
            return self.compile_inner(request);
        };
        let output = match dep_info::prepare(&request, &path) {
            Ok(output) => output,
            Err(failure) => {
                let mut result = Compilation::empty();
                result.failure = Some(failure);
                return result;
            }
        };
        let mut result = self.compile_inner(request);
        if result.succeeded() {
            match dep_info::write(&result, &output) {
                Ok(()) => result.dependency_info = Some(path),
                Err(failure) => result.failure = Some(failure),
            }
        }
        result
    }

    fn compile_inner(&self, request: CompileRequest) -> Compilation {
        let mut result = Compilation::empty();
        if let Some(identity) = &request.crate_identity {
            if !matches!(module_inputs::segments(&identity.name), Ok(segments) if segments.len() == 1)
            {
                result.failure = Some(CompileFailure::new(
                    FailureKind::Input,
                    "crate identity requires one valid identifier",
                ));
                return result;
            }
        }
        if request.test_sources.is_some() && !request.builds_tests() {
            result.failure = Some(CompileFailure::new(
                FailureKind::Input,
                "test source selection requires a test-plan or test-executable artifact",
            ));
            return result;
        }
        // Each crate is compiled under its own options, as rustc does: the
        // entry's tree under the host facts plus `--cfg` (and `test` when
        // building tests), each explicit dependency tree under the host facts
        // plus its own, `core`/`std` under the host facts alone.
        let host_cfg = toolchain::ToolchainInfo::current().host_cfg;
        let cfg_set = |options: &[String]| -> Result<crate::syntax::cfg::CfgSet, String> {
            let mut set = crate::syntax::cfg::CfgSet::default();
            for option in host_cfg.iter().chain(options) {
                set.insert(option)?;
            }
            Ok(set)
        };
        let mut entry_options = request.cfg.clone();
        if request.builds_tests() {
            entry_options.push("test".to_string());
        }
        let cfg_sets = cfg_set(&[]).and_then(|host| {
            let entry = cfg_set(&entry_options)?;
            let dependencies = request
                .module_sources
                .iter()
                .map(|source| Ok((source.module.clone(), cfg_set(&source.cfg)?)))
                .collect::<Result<HashMap<_, _>, String>>()?;
            Ok((host, entry, dependencies))
        });
        let (host_cfg_set, cfg, dependency_cfg) = match cfg_sets {
            Ok(sets) => sets,
            Err(message) => {
                result.failure = Some(CompileFailure::new(FailureKind::Input, message));
                return result;
            }
        };
        let cfg_of = |module: &str| {
            if module == "core"
                || module == "std"
                || module.starts_with("core::")
                || module.starts_with("std::")
            {
                return &host_cfg_set;
            }
            module_inputs::source_of(module, &request.module_sources)
                .and_then(|source| dependency_cfg.get(&source.module))
                .unwrap_or(&cfg)
        };
        let module_sources = match module_inputs::index(&request.module_sources) {
            Ok(modules) => modules,
            Err(failure) => {
                result.failure = Some(failure);
                return result;
            }
        };
        let path = request.input.name().to_path_buf();
        let mut source = match request.input.read() {
            Ok(source) => source,
            Err(failure) => {
                result.failure = Some(failure);
                return result;
            }
        };
        let mut hosted = None;
        if let Emit::Outside { top } | Emit::Simulator { top } = &request.emit {
            let served = matches!(request.emit, Emit::Simulator { .. });
            match crate::cosim::Hosted::new(&source, top.as_deref(), served) {
                Ok(block) => {
                    source = block.source.clone();
                    hosted = Some(block);
                }
                Err(error) => {
                    result.failure = Some(CompileFailure::new(FailureKind::Selection, error));
                    return result;
                }
            }
        }
        // The program's own module goes before a library of that name, which a build tool
        // names for any program of the package.
        let own = request
            .root_name
            .clone()
            .or_else(|| Some(declared_path(&source)?.join("::")));
        let (hidden, named): (Vec<_>, Vec<_>) = (request.libraries.iter().cloned())
            .partition(|library| Some(&library.name) == own.as_ref());
        let libraries = match libraries::find(&named, &request.library_directories) {
            Ok(libraries) => libraries,
            Err(failure) => {
                result.failure = Some(failure);
                return result;
            }
        };
        let aliases = match library_aliases(&libraries) {
            Ok(aliases) => aliases,
            Err(failure) => {
                result.failure = Some(failure);
                return result;
            }
        };
        let file = match &request.input {
            SourceInput::Path(_) => result.sources.add_file(&path, source.clone()),
            SourceInput::Memory { .. } => result
                .sources
                .add(path.display().to_string(), source.clone()),
        };
        result.entry_file = Some(file);
        result.entry_tokens = Lexer::new(file, &source).tokenize(&mut result.diagnostics);

        if request.emit == Emit::Tokens {
            result.artifact = Some(Artifact::Text(tokens_string(&source, &result.entry_tokens)));
            return result;
        }

        let entry_rename = (request.root_name.as_ref())
            .and_then(|name| Some((declared_path(&source)?, name.clone())))
            .filter(|(declared, name)| *declared != [name.as_str()]);
        if let Some((_, name)) = &entry_rename {
            if !matches!(module_inputs::segments(name), Ok(segments) if segments.len() == 1)
                || is_library_name(name)
            {
                result.failure = Some(CompileFailure::new(
                    FailureKind::Input,
                    format!("`{name}` cannot name a library"),
                ));
                return result;
            }
        }
        let names = Names {
            rename: entry_rename.as_ref(),
            aliases: &aliases,
        };
        let scanned = names.scanned(&source, &result.entry_tokens);
        let (scanned, scanned_tokens) = match &scanned {
            Some((text, tokens)) => (text, tokens),
            None => (&source, &result.entry_tokens),
        };
        let Discovered {
            entry_operators,
            dependencies,
            standard,
        } = match discover_dependencies(
            scanned,
            scanned_tokens,
            entry_rename.as_ref(),
            &path,
            path.parent().unwrap_or_else(|| Path::new(".")),
            &self.std_root,
            &module_sources,
            &libraries,
            &aliases,
            self.std_cache.as_deref(),
            &mut result.diagnostics,
        ) {
            Ok(dependencies) => dependencies,
            Err(failure) => {
                result.failure = Some(failure);
                return result;
            }
        };
        let mut operators = parser::FileOperators::from([(file, entry_operators)]);
        let (tokens, renamed) = names.parsed(&source, std::mem::take(&mut result.entry_tokens));
        let entry = parser::Parser::new(&source, tokens, &mut result.diagnostics)
            .with_renamed(renamed)
            .with_custom_operators(&operators)
            .with_cfg(&cfg)
            .parse_module();
        let entry_module = entry
            .path
            .segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect::<Vec<_>>()
            .join("::");
        // What the build gives as source cannot also come from a library.
        let given = request.module_sources.iter().map(|source| &source.module);
        for module in std::iter::once(&entry_module).chain(given) {
            if let Some(found) = libraries
                .iter()
                .find(|found| found.holds(module) || found.names.contains(module))
            {
                result.failure = Some(CompileFailure::new(
                    FailureKind::Input,
                    format!(
                        "module `{module}` is given as source, and is in library {}",
                        found.path.display()
                    ),
                ));
                return result;
            }
        }
        let mut module_crates = HashMap::new();
        let mut source_module_names = HashMap::new();
        // Retain the tokens for editor consumers. Re-lexing is deterministic
        // and avoids cloning every token before the parser takes ownership.
        result.entry_tokens = Lexer::new(file, &source).tokenize(&mut DiagnosticSink::new());
        result.modules.push(entry);
        // A module/path mismatch is found while parsing but is a resolution
        // error, not a parse error: it is held back past the parse gate so
        // resolution still runs and reports everything else, best-effort.
        let mut mismatches = Vec::new();
        for dependency in dependencies {
            let module_name = dependency.module.join("::");
            if let Some(source_name) = dependency.source_module {
                source_module_names.insert(module_name.clone(), source_name);
            }
            if let Some(identity) = module_inputs::owner(&module_name, &request.module_sources) {
                if module_name == entry_module {
                    result.failure = Some(CompileFailure::new(
                        FailureKind::Input,
                        "an imported source crate cannot own the entry module",
                    ));
                    return result;
                }
                module_crates.insert(module_name.clone(), identity.clone());
            }
            let file = if dependency.on_disk {
                result
                    .sources
                    .add_file(&dependency.path, dependency.source.clone())
            } else {
                result.sources.add(
                    dependency.path.display().to_string(),
                    dependency.source.clone(),
                )
            };
            operators.insert(file, dependency.operators);
            let tokens = Lexer::new(file, &dependency.source).tokenize(&mut result.diagnostics);
            let names = Names::of(&module_name, dependency.rename.as_ref(), &aliases);
            let (tokens, renamed) = names.parsed(&dependency.source, tokens);
            let module = parser::Parser::new(&dependency.source, tokens, &mut result.diagnostics)
                .with_renamed(renamed)
                .with_custom_operators(&operators)
                .with_cfg(cfg_of(&module_name))
                .parse_module();
            // The import chose this file by its path, so the file must declare
            // that module. Otherwise its declarations land under another name
            // and the import only reports "no module was loaded", pointing at
            // the import rather than at the declaration that is wrong.
            let declared: Vec<&str> = module
                .path
                .segments
                .iter()
                .map(|segment| segment.text.as_str())
                .collect();
            if declared != dependency.module {
                let expected = dependency.module.join("::");
                let found = if declared.is_empty() {
                    "no module".to_string()
                } else {
                    format!("`module {}`", declared.join("::"))
                };
                mismatches.push(
                    Diagnostic::error(format!(
                        "`{}` is loaded as module `{expected}` but declares {found}",
                        dependency.path.display()
                    ))
                    .with_code(crate::diag::codes::UNRESOLVED_IMPORT)
                    .at(module.path.span)
                    .help(format!(
                        "`use {expected}::…` reads this file because of its path; \
                         declare `module {expected};` here, or move the file to match \
                         the module it declares"
                    )),
                );
            }
            result.modules.push(module);
        }
        result.stats.entry_items = result.entry().map_or(0, |module| module.items.len());
        result.stats.modules = result.modules.len();
        if let Standard::Stored(stored) = &standard {
            result.stats.modules += stored.header.interface.modules.len();
        }

        if result.diagnostics.has_errors() {
            return result;
        }

        match request.emit {
            Emit::Source => {
                result.artifact = result.entry().map(pretty::print_module).map(Artifact::Text);
                return result;
            }
            Emit::Ast => {
                result.artifact = result
                    .entry()
                    .map(|module| Artifact::Text(format!("{module:#?}\n")));
                return result;
            }
            Emit::Tokens => unreachable!(),
            _ => {}
        }

        for mismatch in mismatches {
            result.diagnostics.emit(mismatch);
        }
        let writes_library = request.library_file().is_some();
        if request.keep_written || writes_library {
            result.written = (result.modules.iter())
                .map(|module| crate::library::Written {
                    module: crate::library::outline(module),
                    operators: listed_operators(&operators[&module.span.file]),
                })
                .collect();
        }
        let library_cfg = match (libraries.iter())
            .map(|found| Ok((found.root(), cfg_set(&found.header.unit.cfg)?)))
            .collect::<Result<Vec<_>, String>>()
        {
            Ok(sets) => sets,
            Err(message) => {
                result.failure = Some(CompileFailure::new(FailureKind::Input, message));
                return result;
            }
        };
        let frontend = Frontend {
            cfg_of: &|module: &Module| {
                let name = module_name(module);
                let library = library_cfg.iter().find(|(root, _)| is_below(&name, root));
                library
                    .map_or_else(|| cfg_of(&name), |(_, cfg)| cfg)
                    .clone()
            },
            identity: request.crate_identity.clone().unwrap_or_else(|| {
                let name = entry_module.split("::").next();
                let name = name.filter(|name| !name.is_empty());
                crate::resolve::CrateIdentity::new(name.unwrap_or("siox"), "")
            }),
            module_crates: &module_crates,
            source_module_names: &source_module_names,
        };
        let mut done = CheckedUnits::default();
        let separate = request.separate_units && !is_library_name(&entry_module);
        if let Standard::Stored(stored) = &standard {
            if stored.load(&mut result, &mut done, &mut operators).is_err() {
                // It is damaged: do without, and write it again.
                let _ = std::fs::remove_file(&stored.path);
                return self.compile_inner(request.clone());
            }
            if !result.written.is_empty() {
                result
                    .written
                    .extend(done.written.iter().map(|module| crate::library::Written {
                        module: module.clone(),
                        operators: listed_operators(&operators[&module.span.file]),
                    }));
            }
        } else if separate
            || !libraries.is_empty()
            || matches!(standard, Standard::Checked(Some(_)))
        {
            let (library, own) = std::mem::take(&mut result.modules)
                .into_iter()
                .partition(|module| is_library_name(&module_name(module)));
            result.modules = library;
            done.written = result.modules.iter().map(crate::library::outline).collect();
            frontend.expand(&mut result, &[], &operators);
            (done.resolved, done.typed) = frontend.check(&mut result, CheckedUnits::default());
            // Lints of `core` and `std` are never the user's.
            result.diagnostics.keep_errors();
            done.modules = std::mem::replace(&mut result.modules, own);
            if result.diagnostics.has_errors() {
                return result;
            }
            if let Standard::Checked(Some(path)) = &standard {
                standard::write(path, &result, &done, &operators);
            }
        }
        if !libraries.is_empty() {
            if let Err(failure) =
                libraries::load(&libraries, &mut result, &mut done, &mut operators)
            {
                result.failure = Some(failure);
                return result;
            }
            result.library_files = libraries::files(&done);
        }
        let macro_warnings = frontend.expand(&mut result, &done.written, &operators);
        if request.emit == Emit::Expanded {
            // A module's sum types are lowered into a generated second file
            // of it (`<sum types of m>`): print its items with the entry's,
            // or the expansion names types it never declares (#896).
            result.artifact = result
                .entry()
                .map(|entry| {
                    let name = |module: &Module| {
                        module
                            .path
                            .segments
                            .iter()
                            .map(|segment| segment.text.as_str())
                            .collect::<Vec<_>>()
                            .join("::")
                    };
                    let mut whole = entry.clone();
                    for module in &result.modules[1..] {
                        let generated = result
                            .sources
                            .get(module.span.file)
                            .is_some_and(|file| file.name.starts_with("<sum types of "));
                        if generated && name(module) == name(entry) {
                            whole.items.extend(module.items.iter().cloned());
                        }
                    }
                    crate::syntax::locals::in_order(&mut whole);
                    pretty::print_module(&whole)
                })
                .map(Artifact::Text);
            return result;
        }
        // A dependency's lints are its own compilation's to report, and
        // `core`/`std`'s are never the user's (#902), as rustc's never are.
        // Nor are the compiler's own generated sources' (`<sum types of
        // m>`), whose `#![allow]` met a command-line `-F` (#907). What was
        // checked before (a stored `std`, a compiled library) is checked again
        // where the program instantiates it.
        let dependency_files: Vec<_> = result
            .modules
            .iter()
            .filter(|module| {
                result.library_files.contains(&module.span.file)
                    || Some(module.span.file) != result.entry_file
                        && (in_dependency(module, &request.module_sources)
                            || matches!(
                                module
                                    .path
                                    .segments
                                    .first()
                                    .map(|segment| segment.text.as_str()),
                                Some("core" | "std")
                            ))
            })
            .map(|module| module.span.file)
            .chain(done.modules.iter().map(|module| module.span.file))
            .chain(generated_files(&result.sources))
            .collect();
        // Their directives govern only lints that are dropped anyway.
        let directives = result
            .modules
            .iter()
            .filter(|module| !dependency_files.contains(&module.span.file))
            .flat_map(|module| module.lints.iter().cloned())
            .collect();
        result
            .diagnostics
            .set_lint_levels(request.lints.clone(), directives);
        result.diagnostics.cap_lints_in(dependency_files);
        for warning in macro_warnings {
            result.diagnostics.emit(warning);
        }
        let (mut resolved, mut typed) = frontend.check(&mut result, done);
        // A library holds its modules as they were checked. What follows rewrites them
        // for this program, with what it instantiates.
        let library = (writes_library && !result.diagnostics.has_errors()).then(|| {
            libraries::encode(
                &result,
                &resolved,
                &typed,
                &request,
                &frontend.identity,
                &module_crates,
                &libraries,
            )
        });
        crate::types::fold_metadata_constants(&mut result.modules, &typed);
        // `x::integers` -> `x::high + 1`: later stages see system attributes only.
        crate::types::expand_type_attrs(&mut result.modules, &typed);
        crate::types::expand_constructor_formats(&mut result.modules, &typed);
        crate::types::expand_partial_ranges(&mut result.modules, &typed);
        crate::types::fold_value_lengths(&mut result.modules, &resolved, &typed);
        crate::types::fold_type_attributes(&mut result.modules, &resolved, &mut result.diagnostics);
        crate::types::flatten_slice_chains(&mut result.modules, &mut typed);
        // Tuples become the generic structs they are; see `types::tuples`.
        crate::types::lower_tuples(
            &mut result.modules,
            &mut typed,
            &mut resolved,
            &mut result.sources,
        );
        let written = generated_files(&result.sources);
        result.diagnostics.cap_lints_in(written);
        result.stats.definitions = Some(resolved.defs().len());
        crate::types::refresh_enum_values(
            &result.modules,
            &resolved,
            &mut typed,
            &mut result.diagnostics,
        );
        crate::types::type_instance_slots(&mut result.modules, &resolved);
        result.resolved = Some(resolved);
        result.typed = Some(typed);
        if result.diagnostics.has_errors() {
            for library in hidden {
                let name = library.name;
                result.diagnostics.emit(
                    Diagnostic::warning(format!(
                        "library `{name}` is not used: a module of the program has that name"
                    ))
                    .help(format!(
                        "to use it, name the program's module something else than `{name}`"
                    )),
                );
            }
            return result;
        }

        let typed = result.typed.as_ref().expect("type checking completed");
        let resolved = result.resolved.as_ref().expect("resolution completed");
        let (hierarchy, test_plan) = match &request.emit {
            Emit::Metadata => (
                crate::elab::elaborate_entities(
                    &result.modules,
                    resolved,
                    typed,
                    &mut result.diagnostics,
                    &entry_roots(&result.modules, resolved),
                ),
                None,
            ),
            Emit::Object { top: None } if request.library => (
                crate::elab::elaborate_entities(
                    &result.modules,
                    resolved,
                    typed,
                    &mut result.diagnostics,
                    &entry_roots(&result.modules, resolved),
                ),
                None,
            ),
            Emit::Object { top } => {
                let top = match select_top(&result.modules, resolved, top.as_deref()) {
                    Ok(top) => top,
                    Err(failure) => {
                        result.failure = Some(failure);
                        return result;
                    }
                };
                let hierarchy = crate::elab::elaborate_top(
                    &result.modules,
                    resolved,
                    typed,
                    &mut result.diagnostics,
                    &top,
                );
                if hierarchy.roots.is_empty() {
                    result.failure = Some(CompileFailure::new(
                        FailureKind::Selection,
                        format!("no entity named `{top}`"),
                    ));
                    return result;
                }
                (hierarchy, None)
            }
            Emit::Outside { .. } | Emit::Simulator { .. } => {
                let (hierarchy, plan) = crate::testbench::elaborate_named(
                    &result.modules,
                    resolved,
                    typed,
                    &mut result.diagnostics,
                    crate::cosim::HOST,
                );
                (hierarchy, Some(plan))
            }
            _ if request.builds_tests() => {
                let selected = request.test_sources.as_ref().map(|paths| {
                    let key = |path: &Path| {
                        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
                    };
                    let paths: HashSet<_> = paths.iter().map(|path| key(path)).collect();
                    result
                        .modules
                        .iter()
                        .filter_map(|module| {
                            let source = result.sources.get(module.span.file)?;
                            paths
                                .contains(&key(Path::new(&source.name)))
                                .then_some(module.span.file)
                        })
                        .collect::<HashSet<_>>()
                });
                // Without a selection, tests inside explicit (dependency)
                // modules are not roots, as Cargo never runs a dependency's
                // tests in a dependent's harness; `--test-source` selects them.
                let selected = selected.or_else(|| {
                    let others = !request.module_sources.is_empty() || !libraries.is_empty();
                    others.then(|| {
                        result
                            .modules
                            .iter()
                            .filter(|module| {
                                Some(module.span.file) == result.entry_file
                                    || !in_dependency(module, &request.module_sources)
                                        && !result.library_files.contains(&module.span.file)
                            })
                            .map(|module| module.span.file)
                            .collect::<HashSet<_>>()
                    })
                });
                let (hierarchy, plan) = crate::testbench::elaborate_selected(
                    &result.modules,
                    resolved,
                    typed,
                    &mut result.diagnostics,
                    selected.as_ref(),
                );
                (hierarchy, Some(plan))
            }
            _ => (
                crate::elab::elaborate_entities(
                    &result.modules,
                    resolved,
                    typed,
                    &mut result.diagnostics,
                    &entry_roots(&result.modules, resolved),
                ),
                None,
            ),
        };
        // A crate without tests still builds a harness that runs none, as
        // rustc's `--test` does: a package tool tests every target.
        result.stats.instances = Some(hierarchy.instances.len());
        result.stats.roots = Some(hierarchy.roots.len());
        result.test_plan = test_plan;

        if request.emit == Emit::TestPlan {
            let names = result
                .test_plan
                .as_ref()
                .expect("test planning completed")
                .tests
                .iter()
                .map(|test| format!("{}\n", test.qualified_name))
                .collect::<String>();
            result.artifact = Some(Artifact::Text(names));
            result.hierarchy = Some(hierarchy);
            return result;
        }

        if request.emit == Emit::Tree {
            result.artifact = Some(Artifact::Text(hierarchy.to_tree_string()));
            result.hierarchy = Some(hierarchy);
            return result;
        }

        let base_dir = path.parent().unwrap_or_else(|| Path::new(""));
        // The tables of `Logic` are the same in every program, so an earlier build may
        // have computed them.
        let mut tables = LogicTables::default();
        if let Some(path) = standard.path() {
            let files = (result.modules.iter())
                .filter(|module| is_library_name(&module_name(module)))
                .map(|module| module.span.file)
                .collect();
            tables = standard::read_tables(path, files);
        }
        let design = crate::ir::lower_with(
            &result.modules,
            resolved,
            typed,
            &hierarchy,
            result.test_plan.as_ref(),
            &mut result.diagnostics,
            base_dir,
            request.debug,
            &mut tables,
        );
        if let Some(path) = standard.path() {
            standard::write_tables(path, &tables);
        }
        result.stats.signals = Some(design.signals.len());
        result.stats.processes = Some(design.process_ir.processes.len());
        result.hierarchy = Some(hierarchy);
        result.design = Some(design);
        if request.emit == Emit::Ir {
            result.artifact = result
                .design
                .as_ref()
                .map(|design| Artifact::Text(design.to_ir_string()));
            return result;
        }
        if request.emit == Emit::Groups {
            if !result.diagnostics.has_errors() {
                result.artifact = (result.design.as_ref())
                    .map(|design| Artifact::Text(design.groups_text(&result.sources)));
            }
            return result;
        }
        if !result.diagnostics.has_errors() {
            if let (Some(output), Some(library)) = (request.library_file(), library) {
                let library = library.map_err(|error| std::io::Error::other(error.to_string()));
                match library.and_then(|bytes| std::fs::write(output, bytes)) {
                    Ok(()) => {
                        result.artifact = Some(Artifact::File {
                            kind: FileArtifact::Metadata,
                            path: output.to_path_buf(),
                        })
                    }
                    Err(error) => {
                        result.failure = Some(CompileFailure::new(
                            FailureKind::Output,
                            format!("cannot write {}: {error}", output.display()),
                        ));
                        return result;
                    }
                }
            }
        }
        if request.emit == Emit::Metadata || result.diagnostics.has_errors() {
            return result;
        }
        let hosted = match (hosted, result.design.as_mut()) {
            (Some(hosted), Some(design)) if matches!(request.emit, Emit::Simulator { .. }) => {
                let all = result.hierarchy.as_ref().zip(result.resolved.as_ref());
                design.outside = all.map(|(hierarchy, resolved)| {
                    let modules = &result.modules;
                    let declared = DeclarationIndex::collect(resolved, modules);
                    hosted.served(hierarchy, &declared)
                });
                true
            }
            (Some(hosted), Some(design)) => match hosted.block(design) {
                Ok(block) => {
                    design.outside = Some(block);
                    true
                }
                Err(error) => {
                    result.failure = Some(CompileFailure::new(FailureKind::Selection, error));
                    return result;
                }
            },
            _ => false,
        };
        #[cfg(not(feature = "llvm"))]
        let _ = hosted;
        #[cfg(feature = "llvm")]
        if let Some(design) = result.design.as_mut() {
            // What a host does between two delta cycles no analysis sees.
            if request.groups && !hosted {
                design.run_as_one = design.groups().groups;
            }
            crate::llvm::choose_calls(design, request.calls, request.debug);
        }
        match request.emit {
            Emit::LlvmIr => self.emit_llvm_ir(&mut result, request.debug, request.tests),
            Emit::Object { .. } => {
                let output = request
                    .output
                    .unwrap_or_else(|| FileArtifact::Object.default_path(&path));
                self.emit_object(&mut result, output, request.debug);
            }
            Emit::Outside { .. } => {
                let output = request
                    .output
                    .unwrap_or_else(|| FileArtifact::Plugin.default_path(&path));
                self.emit_plugin(&mut result, output, request.debug, &request.link);
            }
            Emit::Simulator { .. } => {
                let output = request
                    .output
                    .unwrap_or_else(|| FileArtifact::Simulator.default_path(&path));
                self.emit_simulator(&mut result, output, request.debug, &request.link);
            }
            Emit::TestExecutable => {
                let output = request
                    .output
                    .unwrap_or_else(|| FileArtifact::TestExecutable.default_path(&path));
                self.emit_test_executable(
                    &mut result,
                    output,
                    request.debug,
                    &request.link,
                    request.dependency_info.is_some(),
                    request.codegen_units,
                );
            }
            Emit::Metadata
            | Emit::TestPlan
            | Emit::Source
            | Emit::Expanded
            | Emit::Tokens
            | Emit::Ast
            | Emit::Tree
            | Emit::Ir
            | Emit::Groups => {}
        }
        result
    }

    #[cfg(feature = "llvm")]
    /// Run the design's structural invariants, turning any violation into an
    /// error diagnostic. A failure here is a compiler bug rather than a fault in
    /// the source, so it reports as [`FailureKind::Validation`].
    fn validate_design(result: &mut Compilation) -> bool {
        let design = result.design.as_ref().expect("lowering completed");
        let issues = design.validate();
        if issues.is_empty() {
            true
        } else {
            result.failure = Some(CompileFailure::new(
                FailureKind::Validation,
                format!(
                    "cannot generate native code:\n  - {}",
                    issues.join("\n  - ")
                ),
            ));
            false
        }
    }

    #[cfg(feature = "llvm")]
    /// Report an emission that failed. Code the backend cannot build yet is an
    /// error at the user's line, like any other.
    fn backend_failed(result: &mut Compilation, error: String) {
        let design = result.design.as_ref().expect("validated design");
        // Any other failure says what it is about itself.
        let place = (error.starts_with(crate::llvm::UNSUPPORTED_CODE))
            .then(|| crate::llvm::unsupported_code(design))
            .flatten()
            .filter(|span| result.sources.location(*span).is_some());
        let Some(place) = place else {
            result.failure = Some(CompileFailure::new(FailureKind::Backend, error));
            return;
        };
        result.diagnostics.emit(
            Diagnostic::error("the compiler has no native code for something here yet")
                .with_code(crate::diag::codes::UNSUPPORTED_EXPR)
                .at(place)
                .help(
                    "split it: give each value a `let` with its type, and the message moves to \
                     the part it is about",
                ),
        );
    }

    #[cfg(feature = "llvm")]
    /// Emit textual LLVM IR for the validated design: the module a test
    /// executable links when `tests` is set.
    fn emit_llvm_ir(&self, result: &mut Compilation, debug: bool, tests: bool) {
        // The same actionable message `--emit object` gives (#147). A test
        // executable fixes its roots' parameters, as its build does.
        if !tests && !Self::reject_unresolved_widths(result) {
            return;
        }
        if !Self::validate_design(result) {
            return;
        }
        let design = result.design.as_ref().expect("validated design");
        let emitted = if tests {
            crate::llvm::emit_test_module_ir(design, &result.sources, debug)
        } else if debug {
            crate::llvm::emit_module_ir_with_debug(design, &result.sources)
        } else {
            crate::llvm::emit_module_ir(design)
        };
        match emitted {
            Ok(text) => result.artifact = Some(Artifact::Text(text)),
            Err(error) => {
                Self::backend_failed(result, error);
            }
        }
    }

    #[cfg(not(feature = "llvm"))]
    /// Stub for builds without the `llvm` feature: reports that the backend is
    /// unavailable rather than silently emitting nothing.
    fn emit_llvm_ir(&self, result: &mut Compilation, _debug: bool, _tests: bool) {
        result.failure = Some(backend_unavailable());
    }

    /// An unbound parameter reaches the backend as a zero width. Both native
    /// paths hit it the same way -- a parametric root with nothing fixing
    /// its parameters -- so both say the same actionable thing, rather than one
    /// naming the fix and the other reporting "unknown width (0)" per signal
    /// from the generic validator.
    #[cfg(feature = "llvm")]
    fn reject_unresolved_widths(result: &mut Compilation) -> bool {
        let design = result.design.as_ref().expect("lowering completed");
        if let Some(signal) = design.signals.iter().find(|signal| signal.width == 0) {
            let path = signal.path.clone();
            result.failure = Some(CompileFailure::new(
                FailureKind::Validation,
                format!(
                    "`{path}` has an unresolved width; build a concrete root or a wrapper that fixes its parameters"
                ),
            ));
            return false;
        }
        true
    }

    #[cfg(feature = "llvm")]
    /// Emit a native object exposing the `sx_*` design ABI.
    fn emit_object(&self, result: &mut Compilation, output: PathBuf, debug: bool) {
        if !Self::reject_unresolved_widths(result) {
            return;
        }
        if !Self::validate_design(result) {
            return;
        }
        let design = result.design.as_ref().expect("validated design");
        let emitted = if debug {
            crate::llvm::emit_object_with_debug(design, &result.sources, &output)
        } else {
            crate::llvm::emit_object_checked(design, &result.sources, &output)
        };
        match emitted {
            Ok(()) => {
                result.artifact = Some(Artifact::File {
                    kind: FileArtifact::Object,
                    path: output,
                });
            }
            Err(error) => {
                Self::backend_failed(result, error);
            }
        }
    }

    #[cfg(not(feature = "llvm"))]
    /// Stub for builds without the `llvm` feature.
    fn emit_object(&self, result: &mut Compilation, _output: PathBuf, _debug: bool) {
        result.failure = Some(backend_unavailable());
    }

    #[cfg(feature = "llvm")]
    /// Build a standalone executable containing every `#[test]` entity.
    fn emit_test_executable(
        &self,
        result: &mut Compilation,
        output: PathBuf,
        debug: bool,
        link: &[PathBuf],
        track_link_inputs: bool,
        units: Option<usize>,
    ) {
        if !Self::validate_design(result) {
            return;
        }
        let design = result.design.as_ref().expect("lowering completed");
        match build::build(build::BuildRequest {
            design,
            sources: &result.sources,
            debug,
            output: &output,
            link,
            track_link_inputs,
            codegen_units: units.unwrap_or_else(crate::llvm::default_codegen_units),
            product: build::Product::Tests,
        }) {
            Ok(inputs) => {
                result.native_link_inputs = inputs;
                result.artifact = Some(Artifact::File {
                    kind: FileArtifact::TestExecutable,
                    path: output,
                });
            }
            Err(error) => {
                Self::backend_failed(result, error);
            }
        }
    }

    #[cfg(feature = "llvm")]
    /// Build an executable that simulates one entity for the tools it loads.
    fn emit_simulator(
        &self,
        result: &mut Compilation,
        output: PathBuf,
        debug: bool,
        link: &[PathBuf],
    ) {
        if !Self::validate_design(result) {
            return;
        }
        let built = build::build(build::BuildRequest {
            design: result.design.as_ref().expect("lowering completed"),
            sources: &result.sources,
            debug,
            output: &output,
            link,
            track_link_inputs: false,
            codegen_units: crate::llvm::default_codegen_units(),
            product: build::Product::Simulator,
        });
        match built {
            Ok(_) => {
                result.artifact = Some(Artifact::File {
                    kind: FileArtifact::Simulator,
                    path: output,
                })
            }
            Err(error) => Self::backend_failed(result, error),
        }
    }

    #[cfg(feature = "llvm")]
    /// Link the design and the runtime as a plugin for another simulator, and
    /// write what stands for it in VHDL and in Verilog beside it.
    fn emit_plugin(
        &self,
        result: &mut Compilation,
        output: PathBuf,
        debug: bool,
        link: &[PathBuf],
    ) {
        if !Self::validate_design(result) {
            return;
        }
        let design = result.design.as_ref().expect("lowering completed");
        let block = design.outside.as_ref().expect("a hosted block");
        for (extension, shell) in [
            ("vhd", crate::cosim::vhdl_shell(block)),
            ("v", crate::cosim::verilog_shell(block)),
        ] {
            let path = output.with_extension(extension);
            if let Err(error) = std::fs::write(&path, shell) {
                result.failure = Some(CompileFailure::new(
                    FailureKind::Output,
                    format!("cannot write {}: {error}", path.display()),
                ));
                return;
            }
        }
        let built = build::build(build::BuildRequest {
            design,
            sources: &result.sources,
            debug,
            output: &output,
            link,
            track_link_inputs: false,
            codegen_units: crate::llvm::default_codegen_units(),
            product: build::Product::Plugin,
        });
        match built {
            Ok(_) => {
                result.artifact = Some(Artifact::File {
                    kind: FileArtifact::Plugin,
                    path: output,
                })
            }
            Err(error) => Self::backend_failed(result, error),
        }
    }

    #[cfg(not(feature = "llvm"))]
    /// Stub for builds without the `llvm` feature.
    fn emit_plugin(
        &self,
        result: &mut Compilation,
        _output: PathBuf,
        _debug: bool,
        _link: &[PathBuf],
    ) {
        result.failure = Some(backend_unavailable());
    }

    #[cfg(not(feature = "llvm"))]
    /// Stub for builds without the `llvm` feature.
    fn emit_simulator(
        &self,
        result: &mut Compilation,
        _output: PathBuf,
        _debug: bool,
        _link: &[PathBuf],
    ) {
        result.failure = Some(backend_unavailable());
    }

    #[cfg(not(feature = "llvm"))]
    /// Stub for builds without the `llvm` feature.
    fn emit_test_executable(
        &self,
        result: &mut Compilation,
        _output: PathBuf,
        _debug: bool,
        _link: &[PathBuf],
        _track_link_inputs: bool,
        _units: Option<usize>,
    ) {
        result.failure = Some(backend_unavailable());
    }
}

#[cfg(not(feature = "llvm"))]
/// The failure returned by every backend entry point when the crate was
/// built without the `llvm` feature.
fn backend_unavailable() -> CompileFailure {
    CompileFailure::new(
        FailureKind::Backend,
        "this siox library was built without the `llvm` feature",
    )
}

/// Pick the structural root to compile.
///
/// Roots are entities nothing instantiates. `explicit` names one directly and
/// may be module-qualified to break a tie between equal leaf names. With no
/// explicit choice, exactly one root must exist -- `top` is vendor metadata
/// and deliberately does not participate.
/// The structural roots a compilation builds: entities of the entry file that
/// nothing instantiates. An imported module is a library, so its unused
/// entities are never roots: a generic one has no parameters to elaborate
/// with, and any one of them would make the design's own root ambiguous.
/// A library is analysed as a root when it is itself the entry file.
fn entry_roots(modules: &[Module], resolved: &Resolved) -> HashSet<DefId> {
    let Some(entry) = modules.first() else {
        return HashSet::new();
    };
    let declared: HashSet<DefId> = entry
        .items
        .iter()
        .filter_map(|item| match item {
            // A generic entity is instantiated by its users, as rustc
            // generates no code for a library's generic items; its body is
            // still type-checked.
            Item::Entity(entity) if entity.params.params.is_empty() => {
                resolved.declared(entity.name.span)
            }
            _ => None,
        })
        .collect();
    crate::elab::structural_root_entities(modules, resolved)
        .into_iter()
        .filter(|id| declared.contains(id))
        .collect()
}

fn select_top(
    modules: &[Module],
    resolved: &Resolved,
    explicit: Option<&str>,
) -> Result<String, CompileFailure> {
    let entities: Vec<_> = modules
        .iter()
        .flat_map(|module| &module.items)
        .filter_map(|item| match item {
            Item::Entity(entity) => resolved.declared(entity.name.span).map(|id| {
                let qualified = resolved
                    .qualified_name(id)
                    .unwrap_or_else(|| entity.name.text.clone());
                (id, entity, qualified)
            }),
            _ => None,
        })
        .collect();

    if let Some(top) = explicit {
        if let Some((_, _, qualified)) = entities.iter().find(|(_, _, qualified)| qualified == top)
        {
            return Ok(qualified.clone());
        }
        let matches: Vec<&str> = entities
            .iter()
            .filter(|(_, entity, _)| entity.name.text == top)
            .map(|(_, _, qualified)| qualified.as_str())
            .collect();
        return match matches.as_slice() {
            [qualified] => Ok((*qualified).to_string()),
            [] => Err(CompileFailure::new(
                FailureKind::Selection,
                format!("no entity named `{top}`"),
            )),
            _ => Err(CompileFailure::new(
                FailureKind::Selection,
                format!(
                    "entity name `{top}` is ambiguous ({}); select one by its qualified name",
                    matches.join(", ")
                ),
            )),
        };
    }

    let roots = entry_roots(modules, resolved);
    let tops: Vec<&str> = entities
        .iter()
        .filter(|(id, _, _)| roots.contains(id))
        .map(|(_, _, qualified)| qualified.as_str())
        .collect();
    let generic: Vec<&str> = entities
        .iter()
        .filter(|(_, entity, _)| !entity.params.params.is_empty())
        .map(|(_, _, qualified)| qualified.as_str())
        .collect();
    match tops.as_slice() {
        [top] => Ok((*top).to_string()),
        [] if !generic.is_empty() && generic.len() == entities.len() => Err(CompileFailure::new(
            FailureKind::Selection,
            format!(
                "every entity is generic ({}); a design needs a concrete root: \
                     instantiate one in a wrapper entity, or build a library (`--crate-type lib`)",
                generic.join(", ")
            ),
        )),
        // Entities declared but every one instantiated: almost always they
        // instantiate each other, and `--top` reaches elaboration's cycle
        // diagnostic.
        [] if modules.first().is_some_and(|entry| {
            entry
                .items
                .iter()
                .any(|item| matches!(item, Item::Entity(_)))
        }) =>
        {
            // Elaborating one of them reports the cycle at its entity.
            let file = modules.first().map(|entry| entry.span.file);
            match (entities.iter()).find(|(_, entity, _)| {
                entity.params.params.is_empty() && Some(entity.name.span.file) == file
            }) {
                Some((_, _, qualified)) => Ok(qualified.clone()),
                None => Err(CompileFailure::new(
                    FailureKind::Selection,
                    "no structural root entity: every entity is instantiated by another, \
                     likely an instantiation cycle; name one with `--top` to see it",
                )),
            }
        }
        [] => Err(CompileFailure::new(
            FailureKind::Selection,
            "no structural root entity; name one explicitly with `--top`",
        )),
        _ => Err(CompileFailure::new(
            FailureKind::Selection,
            format!(
                "multiple structural root entities ({}); select one explicitly with `--top`",
                tops.join(", ")
            ),
        )),
    }
}

/// Units that are checked already: what the next one builds on.
#[derive(Default)]
struct CheckedUnits {
    /// Their modules as they were parsed.
    written: Vec<Module>,
    /// The same modules, and generated ones, as they were checked.
    modules: Vec<Module>,
    /// What names mean in them.
    resolved: Resolved,
    /// What their expressions are.
    typed: Typed,
}

/// The passes up to and with checking, which run once for each unit.
struct Frontend<'a> {
    cfg_of: &'a dyn Fn(&Module) -> crate::syntax::cfg::CfgSet,
    identity: crate::resolve::CrateIdentity,
    module_crates: &'a HashMap<String, crate::resolve::CrateIdentity>,
    source_module_names: &'a HashMap<String, String>,
}

impl Frontend<'_> {
    /// Expand the modules of a unit. These passes find macros, enums with payloads
    /// and more in the modules of the units before as those were parsed, `written`;
    /// they stay among the modules, after the unit's own, until it is checked.
    fn expand(
        &self,
        result: &mut Compilation,
        written: &[Module],
        operators: &parser::FileOperators,
    ) -> Vec<Diagnostic> {
        let sink = &mut result.diagnostics;
        let modules = &mut result.modules;
        let sources = &mut result.sources;
        sink.silence(written.iter().map(|module| module.span.file));
        modules.extend(written.iter().cloned());
        let expansions = &mut result.macro_expansions;
        let warnings = crate::syntax::macros::expand_logged(
            modules,
            operators,
            self.cfg_of,
            sources,
            sink,
            expansions,
        );
        crate::syntax::generate::hoist(modules, sources, sink);
        crate::syntax::blocks::flatten(modules, sink);
        crate::syntax::assoc::substitute(modules, sink);
        crate::syntax::assoc::own_constants(modules);
        crate::syntax::methods::self_paths(modules);
        crate::syntax::try_op::lower(modules, sink);
        crate::syntax::sum::lower(modules, sources, sink);
        crate::syntax::macros::derive(modules, operators, sources, sink);
        crate::syntax::macros::hardware_statics(modules, sink);
        crate::syntax::methods::impl_aliases(modules);
        crate::syntax::methods::builtin_paths(modules);
        crate::syntax::methods::struct_defaults(modules);
        crate::syntax::methods::entity_methods(modules, sources, sink);
        warnings
    }

    /// Resolve and check the modules [`Self::expand`] left, on top of the units
    /// before, whose modules join them as they were checked.
    fn check(&self, result: &mut Compilation, before: CheckedUnits) -> (Resolved, Typed) {
        let sink = &mut result.diagnostics;
        let modules = &mut result.modules;
        crate::syntax::imports::desugar(modules, sink);
        crate::syntax::methods::format_constructors(modules);
        sink.silence([]);
        let CheckedUnits {
            written,
            modules: checked,
            resolved: mut base,
            typed,
        } = before;
        let names: HashSet<String> = written.iter().map(module_name).collect();
        modules.retain(|module| !names.contains(&module_name(module)));
        base.import(&checked);
        modules.extend(checked);
        let resolved = crate::resolve::resolve_mounted_modules(
            modules,
            sink,
            &self.identity,
            self.module_crates,
            self.source_module_names,
            base,
        );
        crate::resolve::rewrite_implicit_fields(modules, &resolved);
        result.stats.definitions = Some(resolved.defs().len());
        crate::resolve::normalize_aliases(modules, &resolved, sink);
        crate::resolve::attributes::attach(modules, &resolved, sink);
        crate::resolve::attributes::fold_reads(modules, &resolved, sink);
        crate::types::inline_loop_ranges(modules, &resolved);
        let typed = crate::types::check_unit(modules, &resolved, sink, typed);
        (resolved, typed)
    }
}

/// The files the compiler wrote: `<sum types of m>`, `<derive Eq for P>`.
fn generated_files(sources: &SourceMap) -> Vec<FileId> {
    (sources.iter().zip(0..))
        .filter(|(file, _)| file.name.starts_with('<'))
        .map(|(_, id)| FileId(id))
        .collect()
}

/// `a::b` of `module a::b;`.
fn module_name(module: &Module) -> String {
    let segments: Vec<_> = (module.path.segments.iter())
        .map(|segment| segment.text.as_str())
        .collect();
    segments.join("::")
}

/// Whether `module` is `root` or a module below it.
fn is_below(module: &str, root: &str) -> bool {
    (module.strip_prefix(root)).is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
}

/// The names the program has for libraries that call themselves something else, and
/// what those do.
fn library_aliases(
    libraries: &[libraries::Found],
) -> Result<Vec<(String, String)>, CompileFailure> {
    let mut aliases = Vec::new();
    for found in libraries {
        let root = found.root();
        for name in found.names.iter().filter(|name| *name != root) {
            if name.contains("::") || root.contains("::") {
                let path = found.path.display();
                return Err(CompileFailure::new(
                    FailureKind::Input,
                    format!("library {path} declares module `{root}`, not `{name}`"),
                ));
            }
            aliases.push((name.clone(), root.to_string()));
        }
    }
    Ok(aliases)
}

/// Read each alias in a file as the library's own name: the text with those names,
/// its tokens, and the new names by where the old ones are. `None` if there are none.
#[allow(clippy::type_complexity)]
fn rename_libraries(
    source: &str,
    tokens: &[Token],
    aliases: &[(String, String)],
) -> Option<(String, Vec<Token>, HashMap<Span, String>)> {
    let mut renamed = HashMap::new();
    let mut text = source.to_string();
    for (alias, name) in aliases {
        let from = std::slice::from_ref(alias);
        renamed.extend(mount(source, tokens.to_vec(), from, name).1);
        let tokens = Lexer::new(FileId(0), &text).tokenize(&mut DiagnosticSink::new());
        text = mount(&text, tokens, from, name).2;
    }
    if renamed.is_empty() {
        return None;
    }
    let tokens = Lexer::new(FileId(0), &text).tokenize(&mut DiagnosticSink::new());
    Some((text, tokens, renamed))
}

/// What a file calls modules that this build has under another name.
struct Names<'a> {
    /// The root that the file declares, and its name in this build.
    rename: Option<&'a (Vec<String>, String)>,
    /// The program's names for libraries, and their own.
    aliases: &'a [(String, String)],
}

impl<'a> Names<'a> {
    /// Those of the file of `module`: `core` and `std` know no other libraries.
    fn of(
        module: &str,
        rename: Option<&'a (Vec<String>, String)>,
        aliases: &'a [(String, String)],
    ) -> Self {
        let aliases = if is_library_name(module) {
            &[]
        } else {
            aliases
        };
        Self { rename, aliases }
    }

    /// The file as the scans before the parse read it, with the names of this build:
    /// its text and tokens. `None` if it is the file's own text.
    fn scanned(&self, source: &str, tokens: &[Token]) -> Option<(String, Vec<Token>)> {
        let mounted = self.rename.map(|(declared, name)| {
            let text = mount(source, tokens.to_vec(), declared, name).2;
            let tokens = Lexer::new(FileId(0), &text).tokenize(&mut DiagnosticSink::new());
            (text, tokens)
        });
        let (text, tokens) = match &mounted {
            Some((text, tokens)) => (text.as_str(), tokens.as_slice()),
            None => (source, tokens),
        };
        match rename_libraries(text, tokens, self.aliases) {
            Some((text, tokens, _)) => Some((text, tokens)),
            None => mounted,
        }
    }

    /// The file as it is parsed, so that messages show its own text: its tokens, and
    /// the new names by where the old ones are (#911).
    fn parsed(&self, source: &str, tokens: Vec<Token>) -> (Vec<Token>, HashMap<Span, String>) {
        let (tokens, mut renamed) = match self.rename {
            Some((declared, name)) => {
                let (tokens, renamed, _) = mount(source, tokens, declared, name);
                (tokens, renamed)
            }
            None => (tokens, HashMap::new()),
        };
        let libraries = rename_libraries(source, &tokens, self.aliases);
        renamed.extend(libraries.into_iter().flat_map(|(_, _, renamed)| renamed));
        (tokens, renamed)
    }
}

/// Whether this is a module of `core` or `std`.
fn is_library_name(module: &str) -> bool {
    matches!(module.split("::").next(), Some("core" | "std"))
}

/// One file reached through the import graph, kept with its text so the
/// pre-parse operator scan does not have to read it twice.
struct DependencySource {
    /// The custom operators the file sees.
    operators: parser::VisibleOperators,
    /// Path the dependency was read from.
    path: PathBuf,
    /// The module path an import asked for, which chose `path`. The file's
    /// own `module` declaration must match it.
    module: Vec<String>,
    /// Original module path when the dependency is mounted under an alias.
    source_module: Option<String>,
    /// Full source text of the dependency.
    source: String,
    /// Whether the loader read a file rather than using compiler-embedded source.
    on_disk: bool,
    /// The path the file declares and the alias it is mounted under, for a
    /// renamed dependency (`--module serial=…` of `module uart;`).
    rename: Option<(Vec<String>, String)>,
}

/// What a program is made of.
struct Discovered {
    /// The operators the entry sees.
    entry_operators: parser::VisibleOperators,
    /// The files to parse, in the order they were found.
    dependencies: Vec<DependencySource>,
    /// How to come by `core` and `std`.
    standard: Standard,
}

/// Read the exact transitive import graph before the full parse and collect
/// every custom-operator declaration it contains: the entry's visible
/// operators, and each dependency with its own. Expression grouping needs
/// the complete precedence table up front; parsing a dependency only after its
/// importer would make that dependency's operators appear undeclared in the
/// importer. Discovery is lexical, so malformed expressions do not hide later
/// `use` declarations and unrelated project files never affect the grammar.
#[allow(clippy::too_many_arguments)]
fn discover_dependencies(
    entry_source: &str,
    entry_tokens: &[Token],
    entry_rename: Option<&(Vec<String>, String)>,
    entry_path: &Path,
    source_root: &Path,
    std_root: &Path,
    module_sources: &HashMap<Vec<String>, &SourceInput>,
    libraries: &[libraries::Found],
    aliases: &[(String, String)],
    mut std_cache: Option<&Path>,
    sink: &mut DiagnosticSink,
) -> Result<Discovered, CompileFailure> {
    let load_key = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    // Files are numbered in load order, the entry first.
    let mut loaded = HashMap::from([(load_key(entry_path), 0)]);
    // The file each module path read, `None` when there is none.
    let mut files: HashMap<Vec<String>, Option<usize>> = HashMap::new();
    // Library roots: every explicit module, and the entry's declared module
    // (a dependency compiled on its own finds its submodules as a dependent
    // does).
    let mut roots: Vec<(Vec<String>, PathBuf)> = module_sources
        .iter()
        .map(|(root, input)| (root.clone(), input.name().to_path_buf()))
        .collect();
    let mut entry_root = Vec::new();
    let mut tokens = entry_tokens
        .iter()
        .filter(|token| token.kind != TokenKind::Comment);
    if tokens
        .next()
        .is_some_and(|token| token.kind == TokenKind::Module)
    {
        for token in tokens {
            match token.kind {
                TokenKind::Ident => entry_root.push(
                    entry_source[token.span.start as usize..token.span.end as usize].to_string(),
                ),
                TokenKind::ColonColon => {}
                _ => break,
            }
        }
    }
    // Building a part of `core` or `std` itself takes no stored one.
    if is_library_name(&entry_root.join("::")) {
        std_cache = None;
    }
    if !entry_root.is_empty() {
        roots.push((entry_root, entry_path.to_path_buf()));
    }
    // A renamed dependency, as Cargo's `serial = { package = "my-uart" }`:
    // `--module serial=…` names a file declaring `module my_uart`. Its tree is
    // mounted under the alias, its own name included.
    let renames: HashMap<String, Vec<String>> = module_sources
        .iter()
        .filter(|(root, _)| root.len() == 1)
        .filter_map(|(root, input)| {
            let declared = declared_path(&input.read().ok()?)?;
            (declared != *root).then(|| (root[0].clone(), declared))
        })
        .chain(entry_rename.map(|(declared, name)| (name.clone(), declared.clone())))
        .collect();
    // Each file's own operators, and the modules it imports.
    let mut declared = vec![parser::discover_custom_operators(
        entry_source,
        entry_tokens,
    )];
    let mut imports = vec![discover_import_modules(
        entry_source,
        entry_tokens,
        module_sources,
    )];
    let mut queue: VecDeque<Vec<String>> = imports[0].clone().into();
    let mut preludes = vec![vec!["core".to_string(), "prelude".to_string()]];
    queue.push_front(preludes[0].clone());
    if std_root.join("prelude.siox").exists() {
        preludes.push(vec!["std".to_string(), "prelude".to_string()]);
        queue.push_back(preludes[1].clone());
    }

    // What a library refers to in `core` and `std` must be there.
    let standard = libraries
        .iter()
        .flat_map(|found| &found.header.interface.standard);
    queue.extend(standard.map(|file| file.module.split("::").map(str::to_string).collect()));

    let mut missing_std_reported = false;
    let mut dependencies: Vec<DependencySource> = Vec::new();
    // Which of the files above each of them is.
    let mut places = Vec::new();
    // The modules of `core` and `std` that are imported from elsewhere, until it is
    // known whether they are stored.
    let mut library_modules = Vec::new();
    let mut standard = Standard::Checked(None);
    loop {
        let Some(module) = queue.pop_front() else {
            let Some(directory) = std_cache.take() else {
                break;
            };
            let imported: Vec<_> = (library_modules.iter())
                .map(|module: &Vec<String>| module.join("::"))
                .collect();
            let place = standard::place(directory, std_root, imported);
            if let Some(stored) = place.as_ref().and_then(|(_, path)| standard::read(path)) {
                for head in &stored.header.interface.modules {
                    let module = head.name.split("::").map(str::to_string).collect();
                    files.insert(module, Some(declared.len()));
                    declared.push(operator_table(&head.operators));
                    imports.push(Vec::new());
                }
                standard = Standard::Stored(Box::new(stored));
                break;
            }
            if let Some((modules, path)) = place {
                // What is stored has the same order, whichever program is first.
                let names = modules.iter().map(|name| name.split("::"));
                queue.extend(names.map(|name| name.map(str::to_string).collect::<Vec<_>>()));
                standard = Standard::Checked(Some(path));
            }
            for module in library_modules.drain(..) {
                files.remove(&module);
                queue.push_back(module);
            }
            continue;
        };
        if files.contains_key(&module) {
            continue;
        }
        files.insert(module.clone(), None);
        let name = module.join("::");
        if std_cache.is_some() && is_library_name(&name) {
            library_modules.push(module);
            continue;
        }
        if let Some(found) = libraries.iter().find(|found| found.holds(&name)) {
            if found.names.is_empty() {
                sink.emit(
                    Diagnostic::error(format!(
                        "`{name}` is in a library of a library, {}",
                        found.path.display()
                    ))
                    .with_code(crate::diag::codes::UNRESOLVED_IMPORT)
                    .help(format!(
                        "to use it here, add `--extern {}=PATH`",
                        found.root()
                    )),
                );
                continue;
            }
            let modules = &found.header.interface.modules;
            if let Some(head) = modules.iter().find(|head| head.name == name) {
                files.insert(module, Some(declared.len()));
                declared.push(operator_table(&head.operators));
                imports.push(Vec::new());
            }
            continue;
        }
        let is_std = module.first().is_some_and(|segment| segment == "std");
        if is_std && !std_root.is_dir() {
            if !missing_std_reported {
                sink.emit(
                    Diagnostic::error(format!("no standard library at `{}`", std_root.display()))
                        .with_code(crate::diag::codes::UNRESOLVED_IMPORT)
                        .help("configure Compiler with the directory containing logic.siox, bits.siox, and the other std modules"),
                );
                missing_std_reported = true;
            }
            continue;
        }
        let explicit = module_sources.get(&module);
        let path = explicit.map_or_else(
            || {
                library_module_file(&roots, &module)
                    .filter(|path| path.is_file())
                    .unwrap_or_else(|| match entry_rename {
                        // Beside the entry, files have the names it declares.
                        Some((declared, name)) if module[0] == *name => {
                            let path = [declared, &module[1..]].concat();
                            module_file(source_root, std_root, &path)
                        }
                        _ => module_file(source_root, std_root, &module),
                    })
            },
            |input| input.name().to_path_buf(),
        );
        let key = load_key(&path);
        if let Some(&file) = loaded.get(&key) {
            files.insert(module, Some(file));
            continue;
        }
        let (source, on_disk) = match explicit {
            Some(input) => (
                input.read().map_err(|failure| {
                    CompileFailure::new(
                        FailureKind::Input,
                        format!("explicit module `{}`: {failure}", module.join("::")),
                    )
                })?,
                matches!(input, SourceInput::Path(_)),
            ),
            None => match core_source(&module) {
                Some(source) => (source.to_string(), false),
                None => match std::fs::read_to_string(&path) {
                    Ok(source) => (source, true),
                    Err(_) => continue,
                },
            },
        };
        let rename = module
            .first()
            .and_then(|alias| Some((renames.get(alias)?.clone(), alias.clone())));
        let source_module = rename
            .as_ref()
            .and_then(|_| declared_path(&source))
            .map(|segments| segments.join("::"));
        let mut discovery_sink = DiagnosticSink::new();
        let tokens = Lexer::new(FileId(0), &source).tokenize(&mut discovery_sink);
        let renamed = Names::of(&name, rename.as_ref(), aliases).scanned(&source, &tokens);
        let (scanned, tokens) = match &renamed {
            Some((text, tokens)) => (text.as_str(), tokens),
            None => (source.as_str(), &tokens),
        };
        files.insert(module.clone(), Some(declared.len()));
        loaded.insert(key, declared.len());
        places.push(declared.len());
        declared.push(parser::discover_custom_operators(scanned, tokens));
        let imported = discover_import_modules(scanned, tokens, module_sources);
        queue.extend(imported.iter().cloned());
        imports.push(imported);
        dependencies.push(DependencySource {
            operators: Rc::default(),
            path,
            module,
            source_module,
            source,
            on_disk,
            rename,
        });
    }
    // Every file imports the preludes.
    let imports: Vec<Vec<usize>> = (imports.iter())
        .map(|modules| {
            let modules = modules.iter().chain(&preludes);
            modules.filter_map(|module| files[module]).collect()
        })
        .collect();
    let visible = visible_operators(&declared, &imports);
    for (dependency, place) in dependencies.iter_mut().zip(places) {
        dependency.operators = Rc::clone(&visible[place]);
    }
    Ok(Discovered {
        entry_operators: Rc::clone(&visible[0]),
        dependencies,
        standard,
    })
}

/// [`listed_operators`], back as a table.
fn operator_table(operators: &[crate::library::Operator]) -> HashMap<String, u8> {
    let words = operators.iter();
    words
        .map(|word| (word.symbol.clone(), word.precedence))
        .collect()
}

/// A table of operators as a compiled library holds it.
fn listed_operators(operators: &HashMap<String, u8>) -> Vec<crate::library::Operator> {
    let mut listed: Vec<_> = (operators.iter())
        .map(|(symbol, &precedence)| crate::library::Operator {
            symbol: symbol.clone(),
            precedence,
        })
        .collect();
    listed.sort();
    listed
}

/// The custom operators each file sees: its own and those of every file it
/// reaches through its imports. What a file means never depends on who
/// imports it.
fn visible_operators(
    declared: &[HashMap<String, u8>],
    imports: &[Vec<usize>],
) -> Vec<parser::VisibleOperators> {
    let mut importers = vec![Vec::new(); declared.len()];
    for (file, targets) in imports.iter().enumerate() {
        for &target in targets {
            importers[target].push(file);
        }
    }
    // The declaring files each file sees, in load order. Few files declare
    // operators, so walking up from each is cheap.
    let mut seen = vec![Vec::new(); declared.len()];
    for (declaring, _) in (declared.iter().enumerate()).filter(|(_, own)| !own.is_empty()) {
        let mut reached = vec![false; declared.len()];
        let mut pending = vec![declaring];
        while let Some(file) = pending.pop() {
            if !std::mem::replace(&mut reached[file], true) {
                seen[file].push(declaring);
                pending.extend(&importers[file]);
            }
        }
    }
    let mut tables: HashMap<Vec<usize>, parser::VisibleOperators> = HashMap::new();
    seen.into_iter()
        .map(|files| {
            let own = |files: &[usize]| {
                let entries = files.iter().flat_map(|&file| &declared[file]);
                Rc::new(entries.map(|(key, value)| (key.clone(), *value)).collect())
            };
            let table = tables.entry(files);
            let table = table.or_insert_with_key(|files| own(files));
            Rc::clone(table)
        })
        .collect()
}

/// The path of a source's `module` declaration.
fn declared_path(source: &str) -> Option<Vec<String>> {
    let tokens = Lexer::new(FileId(0), source).tokenize(&mut DiagnosticSink::new());
    let mut tokens = tokens.iter().filter(|t| t.kind != TokenKind::Comment);
    (tokens.next()?.kind == TokenKind::Module).then_some(())?;
    let mut path = Vec::new();
    for token in tokens {
        match token.kind {
            TokenKind::Ident => path.push(
                source
                    .get(token.span.start as usize..token.span.end as usize)?
                    .to_string(),
            ),
            TokenKind::ColonColon => {}
            _ => break,
        }
    }
    (!path.is_empty()).then_some(path)
}

/// A dependency declaring `module from` (`vendor::uart`) mounted as `to`:
/// every path starting at `from` starts at `to` instead, the `module` line,
/// `use` paths and qualified paths. Returns the tokens with `from`'s later
/// segments dropped, the renamed tokens' new text by span, and the mounted
/// source text. A file that declares a type named like its root (`struct
/// uart`) keeps its qualified paths, which mean that type (`uart::make()`);
/// only `module` and `use` paths are renamed there (#911). A value of that
/// name (a field, a parameter, `let uart`) shadows attribute reads alone
/// (`uart::length`): what is called, qualifies more, or is declared in the
/// file is the module's (`uart::helper()`, #952).
fn mount(
    source: &str,
    tokens: Vec<Token>,
    from: &[String],
    to: &str,
) -> (Vec<Token>, HashMap<Span, String>, String) {
    let text = |t: &Token| &source[t.span.start as usize..t.span.end as usize];
    let code: Vec<usize> = (0..tokens.len())
        .filter(|&i| tokens[i].kind != TokenKind::Comment)
        .collect();
    let kind = |k: usize| code.get(k).map(|&i| &tokens[i].kind);
    let is_root =
        |k: usize| kind(k) == Some(&TokenKind::Ident) && text(&tokens[code[k]]) == from[0];
    let before = |k: usize| k.checked_sub(1).and_then(kind);
    let shadowed = (0..code.len()).any(|k| {
        is_root(k)
            && matches!(
                before(k),
                Some(
                    TokenKind::Struct
                        | TokenKind::Enum
                        | TokenKind::Entity
                        | TokenKind::Trait
                        | TokenKind::Type
                )
            )
    });
    let bound = (0..code.len()).any(|k| {
        is_root(k)
            && (matches!(
                before(k),
                Some(TokenKind::Fn | TokenKind::Let | TokenKind::Const | TokenKind::Static)
            ) || kind(k + 1) == Some(&TokenKind::Colon))
    });
    let declared: HashSet<&str> = (0..code.len())
        .filter(|&k| {
            matches!(
                before(k),
                Some(TokenKind::Const | TokenKind::Static | TokenKind::Fn | TokenKind::Enum)
            )
        })
        .map(|k| text(&tokens[code[k]]))
        .collect();
    // Whether `root::name` names the module's `name`, at `name`'s token.
    let member = |k: usize| {
        !shadowed
            && (!bound
                || matches!(kind(k + 1), Some(TokenKind::LParen | TokenKind::ColonColon))
                || code
                    .get(k)
                    .is_some_and(|&i| declared.contains(text(&tokens[i]))))
    };
    let mut renamed = HashMap::new();
    let mut dropped = HashSet::new();
    let mut out = String::with_capacity(source.len());
    let mut copied = 0;
    for k in 0..code.len() {
        if !is_root(k) {
            continue;
        }
        let before = before(k);
        if matches!(before, Some(TokenKind::ColonColon | TokenKind::Dot)) {
            continue;
        }
        let last = k + 2 * (from.len() - 1);
        let whole = from.iter().enumerate().skip(1).all(|(j, segment)| {
            kind(k + 2 * j - 1) == Some(&TokenKind::ColonColon)
                && kind(k + 2 * j) == Some(&TokenKind::Ident)
                && text(&tokens[code[k + 2 * j]]) == segment
        });
        let declaring = matches!(before, Some(TokenKind::Module | TokenKind::Use));
        if !whole
            || !(declaring || kind(last + 1) == Some(&TokenKind::ColonColon) && member(last + 2))
        {
            continue;
        }
        let head = &tokens[code[k]];
        renamed.insert(head.span, to.to_string());
        dropped.extend((k + 1..=last).map(|k| code[k]));
        out.push_str(&source[copied..head.span.start as usize]);
        out.push_str(to);
        copied = tokens[code[last]].span.end as usize;
    }
    out.push_str(&source[copied..]);
    let kept = tokens
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !dropped.contains(i))
        .map(|(_, token)| token)
        .collect();
    (kept, renamed, out)
}

/// Module paths a file's `use` declarations may need loaded, at module level
/// or inside blocks. Each import leaf proposes its owning module, and also
/// itself, since `use std::math;` imports a module; a candidate with no file
/// behind it is skipped by the caller. Nested groups, `self`, globs, and
/// `self::`/`super::` paths are followed. Aliases (`type X = …`) are not
/// imports.
fn discover_import_modules(
    source: &str,
    tokens: &[Token],
    module_sources: &HashMap<Vec<String>, &SourceInput>,
) -> Vec<Vec<String>> {
    let tokens: Vec<&Token> = tokens
        .iter()
        .filter(|t| t.kind != TokenKind::Comment)
        .collect();
    let text = |token: &Token| {
        source
            .get(token.span.start as usize..token.span.end as usize)
            .unwrap_or("")
            .to_string()
    };
    // The file's own module, for `self::` and `super::`.
    let mut here = Vec::new();
    if tokens.first().is_some_and(|t| t.kind == TokenKind::Module) {
        let mut cursor = 1;
        while let Some(t) = tokens.get(cursor) {
            if t.kind == TokenKind::Ident {
                here.push(text(t));
                cursor += 1;
            } else if t.kind == TokenKind::ColonColon {
                cursor += 1;
            } else {
                break;
            }
        }
    }
    let mut modules: Vec<Vec<String>> = Vec::new();
    let push = |path: Vec<String>, modules: &mut Vec<Vec<String>>| {
        if !path.is_empty() && !modules.contains(&path) {
            modules.push(path);
        }
    };
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != TokenKind::Use && token.kind != TokenKind::Using {
            continue;
        }
        let mut cursor = index + 1;
        // `use Local = a::b::C;` imports from `a::b` like `use a::b::C;`.
        if tokens
            .get(cursor)
            .is_some_and(|t| t.kind == TokenKind::Ident)
            && tokens
                .get(cursor + 1)
                .is_some_and(|t| t.kind == TokenKind::Eq)
        {
            cursor += 2;
        }
        let mut leaves = Vec::new();
        use_tree_leaves(&tokens, &text, &mut cursor, Vec::new(), &mut leaves);
        for (path, glob) in leaves {
            let Some(path) = absolute_use_path(path, &here) else {
                continue;
            };
            // The leaf may be a module, an item in one, or a variant of an
            // enum in one (`m::Enum::Variant`); a file that does not exist
            // is skipped.
            let named = if glob || path.last().is_some_and(|s| s == "self") {
                &path[..path.len() - 1]
            } else {
                &path[..]
            };
            for keep in named.len().saturating_sub(2)..=named.len() {
                push(named[..keep].to_vec(), &mut modules);
            }
        }
    }
    // A fully qualified library path needs no import, as in Rust:
    // `std::ops::Boolean` loads `std::ops`. Other qualified paths load only
    // exact modules the caller supplied, not guessed enum/type namespaces.
    for (index, token) in tokens.iter().enumerate() {
        let starts_path = token.kind == TokenKind::Ident
            && index.checked_sub(1).is_none_or(|prev| {
                !matches!(tokens[prev].kind, TokenKind::ColonColon | TokenKind::Module)
            });
        if !starts_path {
            continue;
        }
        let mut path = vec![text(token)];
        let mut cursor = index + 1;
        while tokens
            .get(cursor)
            .is_some_and(|t| t.kind == TokenKind::ColonColon)
            && tokens
                .get(cursor + 1)
                .is_some_and(|t| t.kind == TokenKind::Ident)
        {
            path.push(text(tokens[cursor + 1]));
            cursor += 2;
        }
        let is_library = matches!(path[0].as_str(), "std" | "core");
        for keep in 1..path.len() {
            if (is_library && keep >= 2) || module_sources.contains_key(&path[..keep]) {
                push(path[..keep].to_vec(), &mut modules);
            }
        }
    }
    modules
}

/// The leaves of one `use` tree starting at `cursor`, as full paths (prefix
/// included) and whether each is a glob.
fn use_tree_leaves(
    tokens: &[&Token],
    text: &dyn Fn(&Token) -> String,
    cursor: &mut usize,
    prefix: Vec<String>,
    out: &mut Vec<(Vec<String>, bool)>,
) {
    let mut path = prefix;
    while let Some(TokenKind::Ident | TokenKind::SelfKw | TokenKind::Super) =
        tokens.get(*cursor).map(|t| t.kind.clone())
    {
        path.push(text(tokens[*cursor]));
        *cursor += 1;
        if !tokens
            .get(*cursor)
            .is_some_and(|t| t.kind == TokenKind::ColonColon)
        {
            break;
        }
        *cursor += 1;
        match tokens.get(*cursor).map(|t| t.kind.clone()) {
            Some(TokenKind::Star) => {
                *cursor += 1;
                path.push("*".to_string());
                out.push((path, true));
                return;
            }
            Some(TokenKind::LBrace) => {
                *cursor += 1;
                while let Some(t) = tokens.get(*cursor) {
                    match t.kind {
                        TokenKind::RBrace => {
                            *cursor += 1;
                            return;
                        }
                        TokenKind::Comma | TokenKind::StrLit => *cursor += 1,
                        TokenKind::Ident
                            if tokens
                                .get(*cursor + 1)
                                .is_some_and(|n| n.kind == TokenKind::Eq) =>
                        {
                            *cursor += 2; // `Local =`
                        }
                        TokenKind::Ident | TokenKind::SelfKw | TokenKind::Super => {
                            use_tree_leaves(tokens, text, cursor, path.clone(), out);
                        }
                        _ => *cursor += 1,
                    }
                }
                return;
            }
            _ => {}
        }
    }
    if !path.is_empty() {
        out.push((path, false));
    }
}

/// `self::`/`super::` made absolute against `here`.
fn absolute_use_path(path: Vec<String>, here: &[String]) -> Option<Vec<String>> {
    match path.first().map(String::as_str) {
        Some("self") if path.len() > 1 => {
            let mut out = here.to_vec();
            out.extend(path.into_iter().skip(1));
            Some(out)
        }
        Some("super") => {
            let mut out = here.to_vec();
            let mut rest = path.as_slice();
            while rest.first().is_some_and(|s| s == "super") {
                out.pop()?;
                rest = &rest[1..];
            }
            out.extend(rest.iter().cloned());
            Some(out)
        }
        _ => Some(path),
    }
}

/// `core`'s modules, compiled into the compiler (siox-paper/docs/std.md): a
/// compiler can never load a `core` it does not match, and a frontend needs
/// no files on disk for it.
const CORE: &[(&str, &str)] = &[
    ("prelude", include_str!("../core/prelude.siox")),
    ("primitive", include_str!("../core/primitive.siox")),
    ("ops", include_str!("../core/ops.siox")),
    ("cmp", include_str!("../core/cmp.siox")),
    ("default", include_str!("../core/default.siox")),
    ("convert", include_str!("../core/convert.siox")),
    ("attrs", include_str!("../core/attrs.siox")),
    ("macros", include_str!("../core/macros.siox")),
    ("fmt", include_str!("../core/fmt.siox")),
    ("intrinsics", include_str!("../core/intrinsics.siox")),
    ("char", include_str!("../core/char.siox")),
    ("array", include_str!("../core/array.siox")),
    ("num", include_str!("../core/num.siox")),
    ("option", include_str!("../core/option.siox")),
    ("result", include_str!("../core/result.siox")),
];

#[cfg(test)]
type CoreEdit = Box<dyn Fn(&str) -> &'static str>;

#[cfg(test)]
thread_local! {
    /// The `core` a test compiles against instead of the embedded one.
    static TEST_CORE: std::cell::RefCell<Option<CoreEdit>> =
        const { std::cell::RefCell::new(None) };
}

/// The embedded source of a `core::` module path.
fn core_source(segments: &[String]) -> Option<&'static str> {
    match segments {
        [root, rest @ ..] if root == "core" => {
            let name = rest.join("/");
            CORE.iter().find(|(n, _)| *n == name).map(|(_, source)| {
                #[cfg(test)]
                if let Some(edited) =
                    TEST_CORE.with(|edit| edit.borrow().as_ref().map(|edit| edit(source)))
                {
                    return edited;
                }
                *source
            })
        }
        _ => None,
    }
}

/// The file backing a module path: `<core>/…` for an embedded `core::` path,
/// under the standard-library root for a `std::` path, otherwise beside the
/// entry file.
/// Whether `module` belongs to an explicit (`--module`) source tree: a
/// dependency of the entry, compiled and tested on its own.
fn in_dependency(module: &crate::syntax::ast::Module, sources: &[ModuleSource]) -> bool {
    let name: Vec<&str> = module
        .path
        .segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect();
    sources.iter().any(|source| {
        let root: Vec<&str> = source.module.split("::").collect();
        name.starts_with(&root)
    })
}

/// A module under an explicit one (`fifo::sync` under `--module
/// fifo=/dep/src/lib.siox`) or under the entry's own module lives beside that
/// file, `/dep/src/sync.siox`: each is a library root, as `std` is and as rustc reads a crate root's
/// submodules beside `lib.rs`. The longest explicit prefix wins.
fn library_module_file(roots: &[(Vec<String>, PathBuf)], segments: &[String]) -> Option<PathBuf> {
    let (root, file) = roots
        .iter()
        .filter(|(root, _)| root.len() < segments.len() && segments.starts_with(root))
        .max_by_key(|(root, _)| root.len())?;
    let mut path = file.parent()?.to_path_buf();
    path.extend(&segments[root.len()..]);
    path.set_extension("siox");
    Some(path)
}

fn module_file(source_root: &Path, std_root: &Path, segments: &[String]) -> PathBuf {
    if segments.first().is_some_and(|segment| segment == "core") {
        let mut path = PathBuf::from("<core>");
        path.extend(&segments[1..]);
        path.set_extension("siox");
        return path;
    }
    let is_std = segments.first().is_some_and(|segment| segment == "std");
    let mut path = if is_std {
        std_root.to_path_buf()
    } else {
        source_root.to_path_buf()
    };
    for segment in &segments[usize::from(is_std)..] {
        path.push(segment);
    }
    path.set_extension("siox");
    path
}

/// Render the token stream for `--emit tokens`, one token per line with its
/// kind and source text.
fn tokens_string(source: &str, tokens: &[Token]) -> String {
    let mut out = String::new();
    for (index, token) in tokens.iter().enumerate() {
        let text = &source[token.span.start as usize..token.span.end as usize];
        let shown = match token.kind {
            TokenKind::Eof => "<eof>".to_string(),
            _ => format!("{text:?}"),
        };
        let kind = format!("{:?}", token.kind);
        let _ = writeln!(out, "   {index:>4}  {kind:<13} {shown}");
    }
    out
}

#[cfg(all(test, feature = "llvm"))]
mod lang_role_tests;

#[cfg(test)]
mod tests {
    use super::{discover_import_modules, select_top, FailureKind};
    use crate::diag::{DiagnosticSink, FileId};
    use crate::resolve;
    use crate::syntax;
    use crate::syntax::lexer::Lexer;

    #[test]
    /// Dependency discovery has to find imports through both spellings, since
    /// `use a::b::{c}` and `pub use a::b::c` name the same module.
    fn lexical_dependency_discovery_matches_both_import_spellings() {
        let source = "module app::user;\n\
            use alpha::math::{Value, \"%%\"};\n\
            pub use beta::logic::Flag;\n\
            type Alias = gamma::Ignored;\n\
            use std::{logic::{Bit, self}, math::*};\n\
            use Renamed = delta::Thing;\n\
            use super::sibling::Item;\n\
            use zeta::colors::Color::Red;\n\
            fn f() { use epsilon::helper; }\n";
        let mut sink = DiagnosticSink::new();
        let tokens = Lexer::new(FileId(0), source).tokenize(&mut sink);
        let found = discover_import_modules(source, &tokens, &std::collections::HashMap::new());
        let names: Vec<String> = found.iter().map(|m| m.join("::")).collect();
        for expected in [
            "alpha::math",
            "beta::logic",
            "beta::logic::Flag", // may itself be a module; skipped if no file
            "std::logic",
            "std::math",
            "delta",
            "app::sibling",
            "epsilon",
            "zeta::colors", // a variant's enum lives in a module
        ] {
            assert!(
                names.iter().any(|n| n == expected),
                "missing {expected} in {names:?}"
            );
        }
        assert!(
            !names.iter().any(|n| n.starts_with("gamma")),
            "an alias is not an import"
        );
    }

    #[test]
    /// When two modules export an entity of the same name, an explicit `--top`
    /// must be qualified; the bare leaf is ambiguous and has to say so.
    fn explicit_top_requires_qualification_when_entity_leaves_collide() {
        let mut sink = DiagnosticSink::new();
        let mut modules = [
            syntax::parse_module(
                FileId(0),
                "module a; pub entity Root {} impl Root {}",
                &mut sink,
            ),
            syntax::parse_module(
                FileId(1),
                "module b; pub entity Root {} impl Root {}",
                &mut sink,
            ),
        ];
        let resolved = resolve::resolve(&mut modules, &mut sink);
        let ambiguous = select_top(&modules, &resolved, Some("Root")).unwrap_err();
        assert_eq!(ambiguous.kind, FailureKind::Selection);
        assert!(ambiguous.message.contains("a::Root"));
        assert!(ambiguous.message.contains("b::Root"));
        assert_eq!(
            select_top(&modules, &resolved, Some("b::Root")).unwrap(),
            "b::Root"
        );
    }

    #[test]
    /// `top` is vendor metadata, not a build directive: default root
    /// selection must ignore it and use structural reachability instead.
    fn default_object_root_is_structural_not_vendor_metadata() {
        let mut sink = DiagnosticSink::new();
        // The entry file comes first, as the compiler loads it.
        let modules = [
            syntax::parse_module(
                FileId(1),
                "module design; entity Preferred {} attr vendor::top for Preferred = 1; entity Other {}",
                &mut sink,
            ),
            syntax::parse_module(
                FileId(0),
                "module vendor; pub attr top: integer for entity;",
                &mut sink,
            ),
        ];
        let mut modules = modules;
        let resolved = resolve::resolve(&mut modules, &mut sink);
        resolve::attributes::attach(&mut modules, &resolved, &mut sink);
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());
        let crate::syntax::ast::Item::Entity(preferred) = &modules[0].items[0] else {
            panic!("expected preferred entity");
        };
        let metadata = resolved
            .resolved(preferred.attrs[0].name.span)
            .and_then(|id| resolved.def(id))
            .expect("vendor metadata remains resolved for output consumers");
        assert_eq!(metadata.module.as_deref(), Some("vendor"));

        let failure = select_top(&modules, &resolved, None).unwrap_err();
        assert_eq!(failure.kind, FailureKind::Selection);
        assert!(failure.message.contains("design::Preferred"));
        assert!(failure.message.contains("design::Other"));
        assert!(failure.message.contains("--top"));
    }

    #[test]
    /// An imported module is a library: its unused entities, generic or not,
    /// never compete with the entry file's root.
    fn imported_entities_are_never_default_roots() {
        let mut sink = DiagnosticSink::new();
        let mut modules = [
            syntax::parse_module(
                FileId(0),
                "module design; use bus::Fanout; entity Root {} impl Root { let f: Fanout<2> = {}; }",
                &mut sink,
            ),
            syntax::parse_module(
                FileId(1),
                "module bus; pub entity Fanout<N: integer> {} impl<N: integer> Fanout<N> {} \
                 pub entity Arbiter<N: integer> {} impl<N: integer> Arbiter<N> {} \
                 pub entity Monitor {} impl Monitor {}",
                &mut sink,
            ),
        ];
        let resolved = resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());
        assert_eq!(
            select_top(&modules, &resolved, None).unwrap(),
            "design::Root"
        );
    }

    #[test]
    /// With exactly one uninstantiated entity, no `--top` is needed.
    fn sole_uninstantiated_entity_is_the_default_object_root() {
        let mut sink = DiagnosticSink::new();
        let mut modules = [syntax::parse_module(
            FileId(0),
            "module design; entity Child {} impl Child {} \
             entity Root {} impl Root { let child: Child = {}; }",
            &mut sink,
        )];
        let resolved = resolve::resolve(&mut modules, &mut sink);
        assert!(!sink.has_errors(), "{:#?}", sink.diagnostics());
        assert_eq!(
            select_top(&modules, &resolved, None).unwrap(),
            "design::Root"
        );
    }
}
