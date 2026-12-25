//! Compiler-owned Make dependency output; no package manager or second analysis pass.

use super::{
    Compilation, CompileFailure, CompileRequest, Emit, FailureKind, FileArtifact, SourceInput,
};
use crate::diag::FileId;
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) struct Output {
    path: PathBuf,
    target: PathBuf,
}

fn failure(message: impl Into<String>) -> CompileFailure {
    CompileFailure::new(FailureKind::Output, message)
}

// Resolve parent symlinks while retaining the requested final directory entry.
fn output_path(path: &Path) -> Result<PathBuf, CompileFailure> {
    let name = path
        .file_name()
        .ok_or_else(|| failure("dependency output needs a filename"))?;
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::canonicalize(parent)
        .map(|parent| parent.join(name))
        .map_err(|error| {
            failure(format!(
                "cannot resolve output directory {}: {error}",
                parent.display()
            ))
        })
}

fn same_path(left: &Path, right: &Path) -> bool {
    // Existing symlinks must not hide an output/source collision.
    fs::canonicalize(left).unwrap_or_else(|_| left.to_path_buf())
        == fs::canonicalize(right).unwrap_or_else(|_| right.to_path_buf())
}

pub(super) fn prepare(request: &CompileRequest, path: &Path) -> Result<Output, CompileFailure> {
    if !matches!(request.input, SourceInput::Path(_)) {
        return Err(failure(
            "dependency info requires disk input, not an unsaved source buffer",
        ));
    }
    let input = std::path::absolute(request.input.name())
        .map_err(|error| failure(format!("cannot resolve dependency input: {error}")))?;
    escape_path(&input, false)?;
    let target = match &request.emit {
        Emit::Metadata => path.to_path_buf(),
        Emit::Object { .. } => request
            .output
            .clone()
            .unwrap_or_else(|| FileArtifact::Object.default_path(request.input.name())),
        Emit::TestExecutable => request
            .output
            .clone()
            .unwrap_or_else(|| FileArtifact::TestExecutable.default_path(request.input.name())),
        _ => {
            return Err(failure(
                "dependency info requires metadata, object or test compilation",
            ))
        }
    };
    let path = output_path(path)?;
    if same_path(&path, request.input.name()) {
        return Err(failure(
            "dependency output would overwrite the input source",
        ));
    }
    if request.emit != Emit::Metadata && same_path(&path, &output_path(&target)?) {
        return Err(failure(
            "dependency output conflicts with the compiled artifact",
        ));
    }
    if let Some(library) = &request.library_output {
        if same_path(&path, &output_path(library)?) {
            return Err(failure(
                "dependency output conflicts with the compiled library",
            ));
        }
    }
    let target = std::path::absolute(&target)
        .map_err(|error| failure(format!("cannot resolve dependency target: {error}")))?;
    escape_path(&target, true)?;
    Ok(Output { path, target })
}

pub(super) fn write(compilation: &Compilation, output: &Output) -> Result<(), CompileFailure> {
    let mut text = format!("{}:", escape_path(&output.target, true)?);
    let mut sources: BTreeSet<_> = compilation
        .sources
        .iter()
        .zip(0..)
        // A library was read, not what it was compiled from.
        .filter(|(_, file)| !compilation.library_files.contains(&FileId(*file)))
        .filter_map(|(source, _)| source.path.as_deref())
        .chain(compilation.libraries.iter().map(PathBuf::as_path))
        .map(|path| {
            std::path::absolute(path).map_err(|error| {
                failure(format!(
                    "cannot resolve dependency source {}: {error}",
                    path.display()
                ))
            })
        })
        .collect::<Result<_, _>>()?;
    sources.extend(compilation.native_link_inputs.iter().cloned());
    for source in sources {
        if same_path(&output.path, &source) {
            return Err(failure(format!(
                "dependency output would overwrite loaded source {}",
                source.display()
            )));
        }
        text.push(' ');
        text.push_str(&escape_path(&source, false)?);
    }
    text.push('\n');
    for path in &compilation.native_link_inputs {
        text.push_str("# link-input: ");
        text.push_str(&escape_path(path, false)?);
        text.push('\n');
    }
    atomic_write(&output.path, text.as_bytes()).map_err(|error| {
        failure(format!(
            "cannot write dependency info {}: {error}",
            output.path.display()
        ))
    })
}

fn escape_path(path: &Path, target: bool) -> Result<String, CompileFailure> {
    let path = path
        .to_str()
        .ok_or_else(|| failure("dependency paths must be UTF-8"))?;
    // Make glob-expands targets before interpreting %, losing the literal-percent quote.
    if target && path.contains('%') && path.contains(['*', '?', '[']) {
        return Err(failure(
            "Make dependency targets cannot combine '%' with wildcard characters",
        ));
    }
    let mut escaped = String::new();
    let quoted = |character| {
        matches!(character, ' ' | '#' | ':' | ';')
            || matches!(character, '*' | '?' | '[')
            || (character == '|' && !target)
            || (character == '%' && target)
    };
    let mut characters = path.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\t' | '\n' | '\r' | '\0' => {
                return Err(failure(
                    "dependency paths cannot contain tabs, newlines or NUL",
                ))
            }
            '=' => return Err(failure("Make dependency paths cannot contain '='")),
            '\\' => {
                let mut count = 1;
                while characters.peek() == Some(&'\\') {
                    characters.next();
                    count += 1;
                }
                let quoting = characters.peek().is_none_or(|&next| quoted(next));
                let count = if characters.peek() == Some(&';') {
                    4 * count
                } else if quoting {
                    2 * count
                } else {
                    count
                };
                escaped.extend(std::iter::repeat_n('\\', count));
            }
            // Recipe-free rules pass semicolon quoting through two Make parser stages.
            ';' => escaped.push_str("\\\\\\;"),
            character if quoted(character) => {
                escaped.push('\\');
                escaped.push(character);
            }
            '$' => escaped.push_str("$$"),
            _ => escaped.push(character),
        }
    }
    Ok(escaped)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (temporary, mut file) = loop {
        let temporary = path.with_file_name(format!(
            ".siox-dep-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let written = file.write_all(bytes);
    drop(file);
    let result = written.and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn make_paths_escape_special_characters_without_lossy_conversion() {
        assert_eq!(
            escape_path(Path::new("a b c#d$e:f\\g"), true).unwrap(),
            "a\\ b\\ c\\#d$$e\\:f\\g"
        );
        for path in ["bad\tname", "bad\nname", "bad\rname", "bad\0name"] {
            assert!(escape_path(Path::new(path), false).is_err());
        }
        assert_eq!(escape_path(Path::new("a%b"), true).unwrap(), "a\\%b");
        assert_eq!(escape_path(Path::new("a%b"), false).unwrap(), "a%b");
        assert!(escape_path(Path::new("a=b"), true).is_err());
        assert!(escape_path(Path::new("a=b"), false).is_err());
        assert!(escape_path(Path::new("a*%.o"), true).is_err());
        assert!(escape_path(Path::new("a*%.siox"), false).is_ok());
    }
}
