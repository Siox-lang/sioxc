//! Validate caller-supplied source locations, not package manifests.

use std::collections::HashMap;

use super::{CompileFailure, FailureKind, SourceInput};
use crate::diag::{DiagnosticSink, FileId};
use crate::syntax::{lexer::Lexer, token::TokenKind};

/// One explicitly located source module, for a project tool or editor.
///
/// The name is the complete declared module path, not a package alias. The
/// source is read only when imports reach it, and retains its original path
/// for diagnostics and compile-time fixture reads. This is source loading,
/// not a compiled-library/ABI format or a dependency-version resolver.
#[derive(Clone, Debug)]
pub struct ModuleSource {
    /// Full source module name, e.g. `vendor::fifo`.
    pub module: String,
    /// Disk source or in-memory overlay at its original path.
    pub input: SourceInput,
    /// Optional source-library owner, inherited by loaded descendant modules.
    /// This is semantic identity, not an extern alias or artifact compatibility hash.
    pub crate_identity: Option<crate::resolve::CrateIdentity>,
    /// Conditional-compilation options for this module and its descendants,
    /// as `--cfg` gives the entry's (`feature="wide"`): each dependency is
    /// compiled under its own options, as rustc compiles each crate.
    pub cfg: Vec<String>,
}

impl ModuleSource {
    /// Associate a module declaration with its exact source location.
    pub fn new(module: impl Into<String>, input: SourceInput) -> Self {
        Self {
            module: module.into(),
            input,
            crate_identity: None,
            cfg: Vec::new(),
        }
    }

    /// Set this module tree's own conditional-compilation options.
    pub fn with_cfg(mut self, options: impl IntoIterator<Item = String>) -> Self {
        self.cfg.extend(options);
        self
    }

    /// Set the defining library identity for this module and loaded descendants.
    pub fn with_crate_identity(mut self, identity: crate::resolve::CrateIdentity) -> Self {
        self.crate_identity = Some(identity);
        self
    }
}

/// The explicit source whose tree holds `module` (the longest matching
/// root), if any.
pub(super) fn source_of<'a>(module: &str, sources: &'a [ModuleSource]) -> Option<&'a ModuleSource> {
    sources
        .iter()
        .filter(|source| {
            module == source.module
                || module
                    .strip_prefix(&source.module)
                    .is_some_and(|suffix| suffix.starts_with("::"))
        })
        .max_by_key(|source| source.module.len())
}

pub(super) fn owner<'a>(
    module: &str,
    sources: &'a [ModuleSource],
) -> Option<&'a crate::resolve::CrateIdentity> {
    sources
        .iter()
        .filter(|source| {
            module == source.module
                || module
                    .strip_prefix(&source.module)
                    .is_some_and(|suffix| suffix.starts_with("::"))
        })
        .filter_map(|source| {
            source
                .crate_identity
                .as_ref()
                .map(|identity| (source.module.len(), identity))
        })
        .max_by_key(|(length, _)| *length)
        .map(|(_, identity)| identity)
}

pub(super) fn index(
    sources: &[ModuleSource],
) -> Result<HashMap<Vec<String>, &SourceInput>, CompileFailure> {
    let mut modules = HashMap::new();
    let mut paths = HashMap::new();
    for source in sources {
        if let Some(identity) = &source.crate_identity {
            if segments(&identity.name)?.len() != 1 {
                return Err(invalid(
                    "source crate identity requires one valid identifier".into(),
                ));
            }
        }
        let segments = segments(&source.module)?;
        if matches!(segments[0].as_str(), "core" | "std") {
            return Err(invalid(format!(
                "explicit modules cannot override `{}`",
                segments[0]
            )));
        }
        if modules.insert(segments, &source.input).is_some() {
            return Err(invalid(format!(
                "duplicate explicit module `{}`",
                source.module
            )));
        }
        let path = std::fs::canonicalize(source.input.name())
            .unwrap_or_else(|_| source.input.name().to_path_buf());
        if let Some(previous) = paths.insert(path, &source.module) {
            return Err(invalid(format!(
                "one source is supplied for both `{previous}` and `{}`; module aliases are not source locations",
                source.module
            )));
        }
    }
    Ok(modules)
}

pub(super) fn segments(name: &str) -> Result<Vec<String>, CompileFailure> {
    let segments: Vec<String> = name.split("::").map(str::to_string).collect();
    if segments.iter().all(|segment| {
        let tokens = Lexer::new(FileId(0), segment).tokenize(&mut DiagnosticSink::new());
        tokens.len() == 2
            && tokens[0].kind == TokenKind::Ident
            && tokens[0].span.start == 0
            && tokens[0].span.end as usize == segment.len()
    }) {
        Ok(segments)
    } else {
        Err(invalid(format!("invalid explicit module name `{name}`")))
    }
}

fn invalid(message: String) -> CompileFailure {
    CompileFailure::new(FailureKind::Input, message)
}
