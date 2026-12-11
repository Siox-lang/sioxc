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
}

impl ModuleSource {
    /// Associate a module declaration with its exact source location.
    pub fn new(module: impl Into<String>, input: SourceInput) -> Self {
        Self {
            module: module.into(),
            input,
        }
    }
}

pub(super) fn index(
    sources: &[ModuleSource],
) -> Result<HashMap<Vec<String>, &SourceInput>, CompileFailure> {
    let mut modules = HashMap::new();
    let mut paths = HashMap::new();
    for source in sources {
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
