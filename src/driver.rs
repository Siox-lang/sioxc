//! `sioxc` command-line adapter.
//!
//! Pipeline orchestration belongs to [`siox::compiler`]. This module owns only
//! argument parsing and terminal presentation; it never provides a second
//! compiler path for tools to accidentally diverge from.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser, ValueEnum};
use siox::compiler::{
    cache_directory, Artifact, CompileRequest, Compiler, Emit, Extern, FileArtifact, ModuleSource,
    SourceInput, ToolchainInfo,
};
use siox::diag::lints::Level;
use siox::syntax::ast::{Item, UsingKind};
use siox::syntax::pretty;

#[derive(Parser)]
#[command(
    name = "sioxc",
    version,
    disable_version_flag = true,
    about = "The siox compiler (Phase 1)"
)]
struct Cli {
    /// The `.siox` file to compile. A sole structural root is selected by
    /// default; bare `sioxc foo.siox` compiles it like `rustc foo.rs`.
    #[arg(
        required_unless_present_any = ["explain", "version", "print"],
        conflicts_with = "explain"
    )]
    file: Option<PathBuf>,
    /// Explain a diagnostic code without compiling a source file.
    #[arg(long, value_name = "CODE")]
    explain: Option<String>,
    /// Diagnostic encoding on stderr; artifacts are unchanged.
    #[arg(long, value_enum, default_value_t = ErrorFormat::Human)]
    error_format: ErrorFormat,
    /// Print compiler version; combine with --verbose for host/backend details.
    #[arg(short = 'V', long)]
    version: bool,
    /// Print compiler-owned information without reading source or writing artifacts.
    #[arg(long, value_enum, value_delimiter = ',')]
    print: Vec<PrintRequest>,
    /// The root entity to build (default: the sole uninstantiated entity). With `--emit
    /// cosim` and `--emit sim` a generic one has its arguments: `--top "Fifo<8, DEPTH = 16>"`.
    #[arg(long)]
    top: Option<String>,
    /// Output path: a native object, a test executable, or the text of an
    /// `--emit` mode that otherwise prints it.
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// Write Make-format source dependencies alongside a successful compilation.
    #[arg(long, value_name = "PATH")]
    dep_info: Option<PathBuf>,
    /// Compile `#[test]` entities into a native test executable, or, with
    /// `--emit ir` or `--emit llvm-ir`, print the IR that executable is built from.
    #[arg(long)]
    test: bool,
    /// Emit Siox source DWARF and disable LLVM optimization.
    #[arg(short = 'g', long)]
    debug: bool,
    /// Which functions native code calls: a choice by use, or all or none of
    /// those it can, to check that it changes no result.
    #[arg(long, value_enum, default_value_t = CliCalls::Chosen, hide = true)]
    calls: CliCalls,
    /// Run each assignment as a process of its own, to check that running
    /// several as one changes no result.
    #[arg(long, hide = true)]
    no_groups: bool,
    /// Compiler artifact to emit. `object,metadata` writes the compiled library too,
    /// beside the object.
    #[arg(
        long = "emit",
        value_enum,
        value_delimiter = ',',
        default_value = "object"
    )]
    emits: Vec<CliEmit>,
    /// Include frontend token/item tracing in textual frontend output.
    #[arg(short, long)]
    verbose: bool,
    /// Directory holding the standard library (`std::logic` -> `<dir>/logic.siox`).
    #[arg(long, global = true, default_value = "std")]
    std: PathBuf,
    /// Exact dependency source module (repeatable NAME=PATH, not a package manifest).
    #[arg(long = "module", value_name = "NAME=PATH", value_parser = module_source)]
    modules: Vec<ModuleSource>,
    /// A compiled library, made with `--emit metadata`, and what this program calls it
    /// (repeatable).
    #[arg(long = "extern", value_name = "NAME=PATH", value_parser = extern_library)]
    libraries: Vec<Extern>,
    /// Where the libraries of libraries are (repeatable: `-L dependency=DIR`).
    #[arg(short = 'L', value_name = "dependency=DIR", value_parser = library_directory)]
    library_directories: Vec<PathBuf>,
    /// The name a compiled library has to others, also of its root module (default: as
    /// the file declares it).
    #[arg(long, value_name = "NAME")]
    crate_name: Option<String>,
    /// `metadata=TEXT` tells libraries of one name apart, such as two versions.
    #[arg(short = 'C', value_name = "metadata=TEXT", value_parser = metadata)]
    metadata: Option<String>,
    /// Limit canonical test roots to declarations owned by this source (repeatable).
    #[arg(long = "test-source", value_name = "PATH")]
    test_sources: Vec<PathBuf>,
    /// Set a conditional-compilation option for `#[cfg]`/`cfg!`, as rustc
    /// (repeatable: `--cfg 'feature="fast"'`, `--cfg name`).
    #[arg(long = "cfg", value_name = "SPEC")]
    cfg: Vec<String>,
    /// Set a cfg option for one `--module` tree, which `--cfg` does not reach:
    /// each crate has its own (repeatable: `--module-cfg 'fifo=feature="wide"'`).
    #[arg(long = "module-cfg", value_name = "NAME=SPEC")]
    module_cfg: Vec<String>,
    /// What the input is, as rustc: a `lib` object needs no single top entity.
    #[arg(long = "crate-type", value_enum, default_value_t = CrateType::Bin)]
    crate_type: CrateType,
    /// Do not report a lint (`-A unused_signal`; `warnings` names them all).
    #[arg(short = 'A', long = "allow", value_name = "LINT")]
    allow: Vec<String>,
    /// Report a lint as a warning (the default).
    #[arg(short = 'W', long = "warn", value_name = "LINT")]
    warn: Vec<String>,
    /// Report a lint as an error (`-D warnings` fails on any warning).
    #[arg(short = 'D', long = "deny", value_name = "LINT")]
    deny: Vec<String>,
    /// As `--deny`, and no `#[allow]` in the source may lower it.
    #[arg(short = 'F', long = "forbid", value_name = "LINT")]
    forbid: Vec<String>,
    /// An object file or library to link into the test executable: the C
    /// side of its `extern "C"` declarations (repeatable).
    #[arg(long, value_name = "FILE")]
    link: Vec<PathBuf>,
    /// Compile a test executable as up to N function partitions in parallel,
    /// as rustc's `-C codegen-units` (default: the host's threads, at most
    /// 4; 1 is serial). A single object or a `-g` build is one unit.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    codegen_units: Option<u32>,
}

fn module_source(value: &str) -> Result<ModuleSource, String> {
    let (module, path) = value.split_once('=').ok_or("expected NAME=PATH")?;
    if module.is_empty() || path.is_empty() {
        return Err("expected nonempty NAME=PATH".into());
    }
    Ok(ModuleSource::new(module, SourceInput::path(path)))
}

fn extern_library(value: &str) -> Result<Extern, String> {
    match value.split_once('=') {
        Some((name, path)) if !name.is_empty() && !path.is_empty() => Ok(Extern {
            name: name.into(),
            path: path.into(),
        }),
        _ => Err("expected NAME=PATH".into()),
    }
}

fn library_directory(value: &str) -> Result<PathBuf, String> {
    let directory = value.strip_prefix("dependency=");
    let directory = directory.filter(|directory| !directory.is_empty());
    directory
        .map(PathBuf::from)
        .ok_or("expected dependency=DIR".into())
}

fn metadata(value: &str) -> Result<String, String> {
    let text = value.strip_prefix("metadata=");
    text.map(str::to_string)
        .ok_or("expected metadata=TEXT".into())
}

/// The `-A`/`-W`/`-D`/`-F` levels in the order they were written, which is
/// the order they apply in: `-D warnings -A unused_signal` denies every lint
/// but `unused_signal`.
fn lint_levels(matches: &clap::ArgMatches, cli: &Cli) -> Vec<(Level, String)> {
    let mut levels = Vec::new();
    for (id, level, names) in [
        ("allow", Level::Allow, &cli.allow),
        ("warn", Level::Warn, &cli.warn),
        ("deny", Level::Deny, &cli.deny),
        ("forbid", Level::Forbid, &cli.forbid),
    ] {
        let Some(indices) = matches.indices_of(id) else {
            continue;
        };
        for (index, name) in indices.zip(names) {
            levels.push((index, level, name.clone()));
        }
    }
    levels.sort_by_key(|(index, _, _)| *index);
    levels
        .into_iter()
        .map(|(_, level, name)| (level, name))
        .collect()
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
enum CrateType {
    Bin,
    Lib,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
enum CliCalls {
    Chosen,
    InPlace,
    Called,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
enum CliEmit {
    Object,
    Metadata,
    TestPlan,
    Source,
    Expanded,
    Tokens,
    Ast,
    Tree,
    Ir,
    Groups,
    LlvmIr,
    /// A library with which a VHDL or Verilog simulator hosts the entity of
    /// `--top`, and beside it the entity (`.vhd`) or module (`.v`) to
    /// instantiate there.
    Cosim,
    /// An executable that simulates the entity of `--top` for a tool that
    /// drives it through VPI, such as cocotb: `./block.sim --vpi LIB`.
    Sim,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ErrorFormat {
    Human,
    Json,
}

impl ErrorFormat {
    fn error(self, message: impl Into<String>) -> ExitCode {
        let diagnostic = siox::diag::Diagnostic::error(message);
        match self {
            Self::Human => eprintln!("error: {}", diagnostic.message),
            Self::Json => eprintln!("{}", diagnostic.render_json(&siox::diag::SourceMap::new())),
        }
        ExitCode::FAILURE
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum PrintRequest {
    /// Names of declared inherited native link-tool inputs; never their values.
    LinkerEnv,
    /// Absolute path of the driver used to link native test executables.
    Linker,
    /// Conditional platform facts for native execution on this compiler's host.
    Cfg,
    /// LLVM's actual native design target triple.
    TargetTriple,
    /// Default artifact filename for FILE and --emit/--test (FILE need not exist).
    FileNames,
}

fn print_queries(cli: &Cli) -> Result<String, String> {
    let mut lines = Vec::new();
    for query in &cli.print {
        lines.push(match query {
            PrintRequest::LinkerEnv => ToolchainInfo::native_linker_environment().join("\n"),
            PrintRequest::Linker => {
                let path = ToolchainInfo::native_linker()?;
                let path = path
                    .to_str()
                    .filter(|path| !path.chars().any(char::is_control))
                    .ok_or("native linker path cannot be represented by a line-based query")?;
                path.to_owned()
            }
            PrintRequest::Cfg => {
                let mut options = ToolchainInfo::current().host_cfg;
                options.extend(cli.cfg.iter().cloned());
                options.sort();
                options.dedup();
                options.join("\n")
            }
            PrintRequest::TargetTriple => ToolchainInfo::current()
                .native_target
                .ok_or("this compiler was built without a native backend")?,
            PrintRequest::FileNames => {
                let input = cli
                    .file
                    .as_deref()
                    .ok_or("--print file-names requires FILE (it need not exist)")?;
                let mut names = Vec::new();
                for emit in &cli.emits {
                    let kind = match emit {
                        CliEmit::Object if cli.test => FileArtifact::TestExecutable,
                        CliEmit::Object => FileArtifact::Object,
                        CliEmit::Metadata if !cli.test => FileArtifact::Metadata,
                        _ => {
                            return Err("--print file-names requires --emit object, --emit \
                                        metadata or --test"
                                .into())
                        }
                    };
                    let path = match &cli.out {
                        // Beside the object.
                        Some(out) if cli.emits.len() > 1 => kind.default_path(out),
                        Some(out) => out.clone(),
                        None => kind.default_path(input),
                    };
                    let filename = path
                        .file_name()
                        .ok_or("the output path has no filename")?
                        .to_str()
                        .ok_or("the output filename is not valid UTF-8")?;
                    if filename.chars().any(char::is_control) {
                        return Err(
                            "the output filename cannot be represented by a line-based query"
                                .into(),
                        );
                    }
                    names.push(filename.to_owned());
                }
                names.join("\n")
            }
        });
    }
    Ok(format!("{}\n", lines.join("\n")))
}

pub fn run() -> ExitCode {
    let matches = Cli::command().get_matches();
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(error) => error.exit(),
    };
    if cli.version {
        let info = ToolchainInfo::current();
        println!("sioxc {}", info.version);
        if cli.verbose {
            println!(
                "binary: sioxc\nrelease: {}\nhost: {}",
                info.version, info.host
            );
            if let Some((major, minor, patch)) = info.llvm_version {
                println!("LLVM version: {major}.{minor}.{patch}");
            }
        }
        return ExitCode::SUCCESS;
    }
    if let Some(code) = &cli.explain {
        return match siox::diag::codes::explanation(code) {
            Some(page) => {
                print!("{page}");
                ExitCode::SUCCESS
            }
            None => cli.error_format.error(format!(
                "no explanation is available for diagnostic code `{code}`"
            )),
        };
    }
    let lints = lint_levels(&matches, &cli);
    let (main, library) = match cli.emits[..] {
        [one] => (one, false),
        [CliEmit::Object, CliEmit::Metadata] | [CliEmit::Metadata, CliEmit::Object]
            if !cli.test =>
        {
            (CliEmit::Object, true)
        }
        _ => {
            return cli
                .error_format
                .error("--emit takes one artifact, or object,metadata without --test")
        }
    };
    if cli.test && !matches!(main, CliEmit::Object | CliEmit::Ir | CliEmit::LlvmIr) {
        return cli
            .error_format
            .error("--test requires --emit object, --emit ir or --emit llvm-ir");
    }
    if !cli.link.is_empty() && !cli.test {
        return cli
            .error_format
            .error("--link links a test executable; pass --test");
    }
    if !cli.print.is_empty() {
        return match print_queries(&cli) {
            Ok(output) => {
                print!("{output}");
                ExitCode::SUCCESS
            }
            Err(error) => cli.error_format.error(error),
        };
    }
    let file = cli
        .file
        .expect("clap requires FILE without --explain, --version or --print");
    let emit = if cli.test && main == CliEmit::Object {
        Emit::TestExecutable
    } else {
        match main {
            CliEmit::Object => Emit::Object { top: cli.top },
            CliEmit::Metadata => Emit::Metadata,
            CliEmit::TestPlan => Emit::TestPlan,
            CliEmit::Source => Emit::Source,
            CliEmit::Expanded => Emit::Expanded,
            CliEmit::Tokens => Emit::Tokens,
            CliEmit::Ast => Emit::Ast,
            CliEmit::Tree => Emit::Tree,
            CliEmit::Ir => Emit::Ir,
            CliEmit::Groups => Emit::Groups,
            CliEmit::LlvmIr => Emit::LlvmIr,
            CliEmit::Cosim => Emit::Outside { top: cli.top },
            CliEmit::Sim => Emit::Simulator { top: cli.top },
        }
    };
    let mut modules = cli.modules;
    for option in &cli.module_cfg {
        let target = option
            .split_once('=')
            .and_then(|(name, spec)| Some((modules.iter_mut().find(|m| m.module == name)?, spec)));
        let Some((module, spec)) = target else {
            return cli.error_format.error(format!(
                "`--module-cfg {option}` names no `--module` (write NAME=SPEC)"
            ));
        };
        module.cfg.push(spec.to_string());
    }
    // A library is a package of its own, as a compiled one is. A module given of
    // the package being compiled is no library, nor one compiled into a library.
    let compiled_library = emit == Emit::Metadata && cli.out.is_some();
    for module in &mut modules {
        let package = module.module.split("::").next().unwrap_or_default();
        if !compiled_library && cli.crate_name.as_deref() != Some(package) {
            let identity = siox::resolve::CrateIdentity::new(package, "");
            module.crate_identity = Some(identity);
        }
    }
    let mut request = CompileRequest::new(SourceInput::path(&file), emit.clone())
        .with_debug(cli.debug)
        .with_groups(!cli.no_groups)
        .with_calls(match cli.calls {
            CliCalls::Chosen => siox::ir::Calls::Chosen,
            CliCalls::InPlace => siox::ir::Calls::InPlace,
            CliCalls::Called => siox::ir::Calls::Called,
        })
        .with_lint_levels(lints)
        .with_link(cli.link)
        .with_module_sources(modules)
        .with_cfg(cli.cfg)
        .with_library(cli.crate_type == CrateType::Lib)
        .with_tests(cli.test);
    if let Some(units) = cli.codegen_units {
        request = request.with_codegen_units(units as usize);
    }
    if !cli.test_sources.is_empty() {
        request = request.with_test_sources(cli.test_sources);
    }
    request = request.with_libraries(cli.libraries, cli.library_directories);
    if cli.metadata.is_some() && cli.crate_name.is_none() {
        return cli.error_format.error("-C metadata needs --crate-name");
    }
    if let Some(name) = &cli.crate_name {
        let metadata = cli.metadata.as_deref().unwrap_or_default();
        request = request
            .with_crate_identity(siox::resolve::CrateIdentity::new(name, metadata))
            .with_root_name(name);
    }
    if library {
        let object = cli.out.clone();
        let object = object.unwrap_or_else(|| FileArtifact::Object.default_path(&file));
        request = request.with_library_output(FileArtifact::Metadata.default_path(&object));
    }
    let output = cli.out.clone();
    if let Some(output) = cli.out {
        request = request.with_output(output);
    }
    if let Some(path) = cli.dep_info {
        request = request.with_dependency_info(path);
    }

    let mut compiler = Compiler::new(cli.std);
    if let Some(directory) = cache_directory() {
        compiler = compiler.with_std_cache(directory);
    }
    // The process ends with it: taking apart what it holds is time for nothing.
    let compilation = std::mem::ManuallyDrop::new(compiler.compile(request));
    if matches!(cli.error_format, ErrorFormat::Json) {
        eprint!("{}", compilation.render_diagnostics_json());
        // Token dumps historically use stderr; JSON mode reserves it for diagnostics.
        if let Some(Artifact::Text(text)) = &compilation.artifact {
            print!("{text}");
        }
        return if compilation.succeeded() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    report_stages(&compilation, &emit);
    if cli.verbose {
        report_frontend(&compilation);
    }

    let rendered = compilation.render_diagnostics();
    if !rendered.is_empty() {
        eprint!("{rendered}");
    }
    if compilation.diagnostics.has_errors() {
        if compilation.resolved.is_none() && !compilation.modules.is_empty() {
            eprintln!(
                "parse failed: {} error(s); later stages skipped",
                compilation.diagnostics.error_count()
            );
        } else if compilation.typed.is_some()
            && compilation.hierarchy.is_none()
            && matches!(
                emit,
                Emit::Tree | Emit::Ir | Emit::LlvmIr | Emit::Object { .. } | Emit::TestExecutable
            )
        {
            eprintln!(
                "semantic analysis failed: {} error(s); later stages skipped",
                compilation.diagnostics.error_count()
            );
        }
    }
    if let Some(failure) = &compilation.failure {
        eprintln!("sioxc: {failure}");
    }

    if let Some(artifact) = &compilation.artifact {
        match artifact {
            // A text artifact honours `--out` as a file does (#963).
            Artifact::Text(text) if output.is_some() => {
                let path = output.as_deref().expect("checked by the guard");
                if let Err(error) = std::fs::write(path, text) {
                    eprintln!("sioxc: cannot write `{}`: {error}", path.display());
                    return ExitCode::FAILURE;
                }
            }
            Artifact::Text(text) => match emit {
                // Preserve the historical token trace on stderr; other
                // textual compiler artifacts are ordinary stdout.
                Emit::Tokens => eprint!("{text}"),
                _ => print!("{text}"),
            },
            Artifact::File { kind, path } => match kind {
                FileArtifact::Object => eprintln!(
                    "compiled -> {} ({} signals)",
                    path.display(),
                    compilation.stats.signals.unwrap_or(0)
                ),
                FileArtifact::TestExecutable => eprintln!(
                    "built test binary {} (run it to execute the testbench)",
                    path.display()
                ),
                FileArtifact::Plugin => eprintln!(
                    "built {} for the simulator to load, and {} or {} to instantiate",
                    path.display(),
                    path.with_extension("vhd").display(),
                    path.with_extension("v").display()
                ),
                FileArtifact::Simulator => eprintln!(
                    "built the simulator {0} (run it with --vpi LIB or --vhpi LIB, the library of what drives it)",
                    path.display()
                ),
                FileArtifact::Metadata => {}
            },
        }
    }

    if compilation.succeeded() {
        if emit == Emit::Metadata {
            eprintln!("check ok");
        }
        ExitCode::SUCCESS
    } else {
        if emit == Emit::Metadata && compilation.diagnostics.has_errors() {
            eprintln!(
                "check failed: {} error(s)",
                compilation.diagnostics.error_count()
            );
        }
        ExitCode::FAILURE
    }
}

/// Print the per-stage progress lines `-v` asks for, using the counts each
/// completed phase left in `CompilationStats`.
fn report_stages(compilation: &siox::compiler::Compilation, emit: &Emit) {
    if compilation.resolved.is_some() {
        eprintln!(
            "== stage 2: parse == {} item(s) in {} module(s)",
            compilation.stats.entry_items, compilation.stats.modules
        );
        eprintln!(
            "== stage 3: resolve == {} definitions",
            compilation.stats.definitions.unwrap_or(0)
        );
    }
    if compilation.typed.is_some() {
        eprintln!("== stage 4: typecheck == complete");
    }
    if matches!(emit, Emit::Tree | Emit::Ir) && compilation.hierarchy.is_some() {
        eprintln!(
            "== stage 5: elaborate == {} instance(s), {} root(s)",
            compilation.stats.instances.unwrap_or(0),
            compilation.stats.roots.unwrap_or(0)
        );
    }
    if *emit == Emit::Ir && compilation.design.is_some() {
        eprintln!(
            "== stage 6: lower == {} signal(s), {} process(es)",
            compilation.stats.signals.unwrap_or(0),
            compilation.stats.processes.unwrap_or(0)
        );
    }
}

/// Print the frontend token/item trace: the entry file's tokens, then a
/// summary line per top-level item.
fn report_frontend(compilation: &siox::compiler::Compilation) {
    if let (Some(file), Some(source)) = (
        compilation.entry_file,
        compilation
            .entry_file
            .and_then(|file| compilation.sources.get(file)),
    ) {
        eprintln!("== lex ({}) ==", source.name);
        let comments = compilation
            .entry_tokens
            .iter()
            .filter(|token| token.kind == siox::syntax::token::TokenKind::Comment)
            .count();
        eprintln!(
            "   {} tokens ({} comment trivia, file {})",
            compilation.entry_tokens.len(),
            comments,
            file.0
        );
    }
    if let Some(module) = compilation.entry() {
        let path = module
            .path
            .segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect::<Vec<_>>()
            .join("::");
        eprintln!("== parse ==\n   module {path}");
        for item in &module.items {
            let (kind, name) = describe_item(item);
            eprintln!("     {kind:<7} {name}");
        }
    }
}

/// A `(kind, name)` pair naming one top-level item for the `-v` trace.
fn describe_item(item: &Item) -> (&'static str, String) {
    match item {
        Item::Fn(function) => ("fn", function.name.text.clone()),
        Item::Macro(m) => ("macro", m.name.text.clone()),
        Item::MacroCall { path, .. } => (
            "invoke",
            format!(
                "{}!",
                path.segments
                    .iter()
                    .map(|segment| segment.text.as_str())
                    .collect::<Vec<_>>()
                    .join("::")
            ),
        ),
        Item::ExternBlock { abi, fns, .. } => ("extern", format!("\"{abi}\" ({} fns)", fns.len())),
        Item::Using(using) => {
            let name = match &using.kind {
                UsingKind::Alias { name, .. } => name.text.clone(),
                UsingKind::Import { base, names } => {
                    let base = base
                        .segments
                        .iter()
                        .map(|segment| segment.text.as_str())
                        .collect::<Vec<_>>()
                        .join("::");
                    let names = names
                        .iter()
                        .map(|name| name.binding().text.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    if base.is_empty() {
                        names
                    } else {
                        format!("{base}::{{{names}}}")
                    }
                }
            };
            match &using.kind {
                UsingKind::Alias { .. } => ("type", name),
                UsingKind::Import { .. } => ("use", name),
            }
        }
        Item::Const(constant) => ("const", constant.name.text.clone()),
        Item::Struct(structure) => ("struct", structure.name.text.clone()),
        Item::View(view) => ("view", view.name.text.clone()),
        Item::Enum(enumeration) => ("enum", enumeration.name.text.clone()),
        Item::Entity(entity) => {
            let prefix = if entity.is_extern { "extern " } else { "" };
            ("entity", format!("{prefix}{}", entity.name.text))
        }
        Item::Impl(implementation) => {
            let target = pretty::type_str(&implementation.target);
            let name = implementation
                .trait_
                .as_ref()
                .map_or(target.clone(), |trait_| {
                    let trait_ = trait_
                        .segments
                        .iter()
                        .map(|segment| segment.text.as_str())
                        .collect::<Vec<_>>()
                        .join("::");
                    format!("{trait_} for {target}")
                });
            ("impl", name)
        }
        Item::Trait(trait_) => ("trait", trait_.name.text.clone()),
        Item::AttrDecl(attribute) => ("attr", attribute.name.text.clone()),
        Item::AttrBinding(binding) => {
            let name = binding
                .name
                .segments
                .iter()
                .map(|segment| segment.text.as_str())
                .collect::<Vec<_>>()
                .join("::");
            match &binding.object {
                Some(object) => ("attr", format!("{name} for {}", object.text)),
                None => ("attr", name),
            }
        }
    }
}
