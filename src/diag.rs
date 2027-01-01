//! Source spans and diagnostics shared by every stage of the siox compiler.
//!
//! This crate is foundational: the lexer, parser, resolver, type checker,
//! elaborator and simulator all attach [`Span`]s to their data and emit
//! [`Diagnostic`]s through a common [`DiagnosticSink`].
//!
//! Spec: see `siox-paper/docs/language.md` Stage 10 (Diagnostics and lint
//! rules) for the required error/warning catalogue and the rendered format.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::Range;
use std::sync::OnceLock;

mod json;
pub mod lints;

/// The multiplicative hash of rustc's `FxHasher`, for the tables that every
/// stage reads by [`Span`] or definition. They are read hundreds of thousands
/// of times in the smallest build, and hashing such a key with the standard
/// library's keyed SipHash took most of each read.
#[derive(Clone, Copy, Default)]
pub(crate) struct FastHasher(u64);

/// A `HashMap` hashed by [`FastHasher`].
pub(crate) type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

impl FastHasher {
    fn add(&mut self, word: u64) {
        self.0 = self
            .0
            .wrapping_add(word)
            .wrapping_mul(0xf135_7aea_2e62_a9c5);
    }
}

impl Hasher for FastHasher {
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.add(u64::from_le_bytes(word));
        }
    }

    fn write_u32(&mut self, value: u32) {
        self.add(value.into());
    }

    fn finish(&self) -> u64 {
        // A product's high bits are the mixed ones, and a table picks its
        // bucket by the low ones.
        self.0.rotate_left(26)
    }
}

/// Identifies a single loaded source file within a [`SourceMap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileId(pub u32);

/// A byte range within a single source file.
///
/// Spans are half-open `[start, end)` byte offsets, mirroring `&str` slicing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    /// Which source file the range is measured in.
    pub file: FileId,
    /// Inclusive start byte offset.
    pub start: u32,
    /// Exclusive end byte offset.
    pub end: u32,
    /// The macro expansion that generated the spanned code: 0 for written
    /// source, otherwise `n` for the `n`th expansion made (the compiler's
    /// expansion log at `n - 1`). Two expansions of one macro reuse the
    /// body's byte ranges, so this keeps their nodes apart wherever later
    /// stages key facts by span, and lets a diagnostic name the invocation.
    /// In the Process IR, [`Span::TRACKED`] marks a number of its own.
    pub expansion: u32,
}

impl Span {
    /// The bit of [`Self::expansion`] that says the rest numbers an entry of
    /// [`TrackedSpans`](crate::ir::process::TrackedSpans): code of a
    /// `#[track_caller]` function, whose failures are its caller's.
    pub const TRACKED: u32 = 1 << 31;

    /// A span covering `range` within `file`.
    pub fn new(file: FileId, range: Range<u32>) -> Self {
        Span {
            file,
            start: range.start,
            end: range.end,
            expansion: 0,
        }
    }

    /// Smallest span covering both `self` and `other` (must share a file).
    /// A node covering a macro argument and the body around it belongs to
    /// the expansion; nested expansions are numbered after their parents,
    /// so the larger id is the innermost.
    pub fn to(self, other: Span) -> Span {
        debug_assert_eq!(self.file, other.file);
        Span {
            file: self.file,
            start: self.start.min(other.start),
            end: self.end.max(other.end),
            expansion: self.expansion.max(other.expansion),
        }
    }
}

/// Owns the text of every source file and maps [`FileId`]s back to names.
#[derive(Default)]
pub struct SourceMap {
    /// Loaded files, indexed by [`FileId`].
    files: Vec<SourceFile>,
    /// Where each line of a file starts, by its index, once a position in it was asked
    /// for: a build asks for the position of every statement it can report.
    lines: Vec<OnceLock<Vec<u32>>>,
}

/// One loaded source file: the name diagnostics print, and its full text.
pub struct SourceFile {
    /// Display name, normally the path the file was read from.
    pub name: String,
    /// The file's complete contents; spans index into this.
    pub text: String,
    /// Actual disk path when read from a file; absent for memory/embedded sources.
    pub path: Option<std::path::PathBuf>,
}

impl SourceMap {
    /// An empty map holding no files.
    pub fn new() -> Self {
        SourceMap::default()
    }

    /// Registers a file's text and returns its id.
    pub fn add(&mut self, name: impl Into<String>, text: impl Into<String>) -> FileId {
        let id = FileId(self.files.len() as u32);
        self.push(SourceFile {
            name: name.into(),
            text: text.into(),
            path: None,
        });
        id
    }

    /// Replace a file's text: a generated file whose spans were allocated
    /// while its text was being written.
    pub fn replace_text(&mut self, id: FileId, text: impl Into<String>) {
        if let Some(file) = self.files.get_mut(id.0 as usize) {
            file.text = text.into();
            self.lines[id.0 as usize] = OnceLock::new();
        }
    }

    /// The file `id` refers to, or `None` if it was never registered.
    pub fn get(&self, id: FileId) -> Option<&SourceFile> {
        self.files.get(id.0 as usize)
    }

    /// Register a source actually read from disk, retaining its path separately from diagnostics.
    pub fn add_file(&mut self, path: &std::path::Path, text: impl Into<String>) -> FileId {
        let id = self.add(path.display().to_string(), text);
        self.files[id.0 as usize].path = Some(path.to_path_buf());
        id
    }

    /// Register a file of a compiled library, with the name and path it had.
    pub(crate) fn push(&mut self, file: SourceFile) {
        self.files.push(file);
        self.lines.push(OnceLock::new());
    }

    /// The offset each line of `file` starts at. There is at least one.
    fn line_starts(&self, file: FileId) -> &[u32] {
        self.lines[file.0 as usize].get_or_init(|| {
            let text = &self.files[file.0 as usize].text;
            let next = text.match_indices('\n').map(|(at, _)| at as u32 + 1);
            std::iter::once(0).chain(next).collect()
        })
    }

    /// Every loaded source file, in registration order, without copying its text.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &SourceFile> {
        self.files.iter()
    }

    /// The rendered source snippet for a span: the line it starts on, with a
    /// caret under the column.
    ///
    /// ```text
    ///    |
    /// 18 |     assert!(y == 99, "the counter should be 99 here");
    ///    |     ^
    /// ```
    ///
    /// `None` when the span names no file. Shared so a runtime failure in a
    /// generated executable and a compile diagnostic draw the same picture --
    /// the alternative is two renderers that drift.
    pub fn snippet(&self, file: FileId, offset: u32) -> Option<String> {
        let source = self.get(file)?;
        let (line, column) = self.line_col(file, offset);
        let start = self.line_starts(file)[line as usize - 1];
        let text = source.text[start as usize..].lines().next()?;
        // A tab occupies one column in `line_col` but renders wider, so it is
        // carried into the caret row to keep the two aligned.
        let indent: String = text
            .chars()
            .take(column as usize - 1)
            .map(|c| if c == '\t' { '\t' } else { ' ' })
            .collect();
        // At least two, so the `|` column lines up with the `   = help:` rows
        // the renderer already emits for labels and help.
        let gutter = line.to_string().len().max(2);
        Some(format!(
            "{blank:>gutter$} |\n{line:>gutter$} | {text}\n{blank:>gutter$} | {indent}^",
            blank = "",
            gutter = gutter,
        ))
    }

    /// Render the stable runtime location for `span`.
    ///
    /// Native executables embed this text so diagnostics do not need to read
    /// source files after compilation and every backend uses the same
    /// filename, line/column, snippet, and caret layout.
    pub fn location(&self, span: Span) -> Option<String> {
        let file = self.get(span.file)?;
        let (line, column) = self.line_col(span.file, span.start);
        let head = format!("{}:{line}:{column}", file.name);
        Some(match self.snippet(span.file, span.start) {
            Some(snippet) => format!("{head}\n{snippet}"),
            None => head,
        })
    }

    /// 1-based `(line, column)` for a byte offset, for diagnostic rendering.
    ///
    /// Columns count bytes within the line (good enough for ASCII source).
    /// Unknown files or out-of-range offsets clamp to `(1, 1)`.
    pub fn line_col(&self, file: FileId, offset: u32) -> (u32, u32) {
        let Some(src) = self.get(file) else {
            return (1, 1);
        };
        let offset = offset.min(src.text.len() as u32);
        let starts = self.line_starts(file);
        let line = starts.partition_point(|start| *start <= offset);
        (line as u32, offset - starts[line - 1] + 1)
    }
}

/// Severity of a [`Diagnostic`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// Compilation cannot produce an artifact. Stages keep going so more
    /// errors surface in one run, but the driver exits non-zero.
    Error,
    /// Something suspicious that does not stop compilation.
    Warning,
    /// Supporting context attached to another diagnostic.
    Note,
    /// A suggested fix.
    Help,
}

impl Severity {
    /// Stable spelling shared by text and JSON diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Note => "note",
            Self::Help => "help",
        }
    }
}

/// Whether a tool can apply an edit without asking the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applicability {
    /// Preserves the intended meaning and contains no placeholders.
    MachineApplicable,
    /// Plausible, but needs human review.
    MaybeIncorrect,
    /// The user must fill in part of the replacement.
    HasPlaceholders,
    /// The producer cannot classify its confidence.
    Unspecified,
}

/// One replacement against the original source, using half-open byte offsets.
#[derive(Clone, Debug)]
pub struct SuggestionEdit {
    /// Source to replace; an empty span inserts at that offset.
    pub span: Span,
    /// Replacement text; an empty string deletes the range.
    pub replacement: String,
}

/// An atomic fix: every edit applies together, never just a subset.
#[derive(Clone, Debug)]
pub struct Suggestion {
    /// Confidence in the entire fix.
    pub applicability: Applicability,
    /// Non-overlapping replacements against one unchanged source snapshot.
    pub edits: Vec<SuggestionEdit>,
}

/// A secondary span attached to a diagnostic ("declared here", etc.).
#[derive(Clone, Debug)]
pub struct Label {
    /// The secondary location being pointed at.
    pub span: Span,
    /// What to say about it.
    pub message: String,
}

/// A single compiler message. See the spec Stage 10 rendered example:
///
/// ```text
/// error[E-P0XX]: cannot assign to input port `ready`
///   --> stream.siox:42:9
/// ```
#[derive(Clone, Debug)]
pub struct Diagnostic {
    /// How serious this message is.
    pub severity: Severity,
    /// Stable code such as `E-P001`. See [`codes`] for the catalogue.
    pub code: Option<&'static str>,
    /// The headline message, rendered next to the severity and code.
    pub message: String,
    /// The location the message is chiefly about, if it has one.
    pub primary: Option<Span>,
    /// Additional locations giving context, such as a prior declaration.
    pub labels: Vec<Label>,
    /// An optional suggested fix, rendered as a trailing `= help:` line.
    pub help: Option<String>,
    /// Supporting facts, rendered as `= note:` lines before the help, such
    /// as where a lint's level was set.
    pub notes: Vec<String>,
    /// Structured fixes for tools; `help` retains their human-readable advice.
    pub suggestions: Vec<Suggestion>,
}

impl Diagnostic {
    /// The human rendering `sioxc` prints: headline, location, snippet,
    /// labels, notes and help, each line newline-terminated.
    pub fn render(&self, sources: &SourceMap) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        let severity = self.severity.as_str();
        match self.code {
            Some(code) => {
                let _ = writeln!(out, "{severity}[{code}]: {}", self.message);
            }
            None => {
                let _ = writeln!(out, "{severity}: {}", self.message);
            }
        }
        if let Some(span) = self.primary {
            let (line, column) = sources.line_col(span.file, span.start);
            let name = sources
                .get(span.file)
                .map(|source| source.name.as_str())
                .unwrap_or("<unknown>");
            let _ = writeln!(out, "  --> {name}:{line}:{column}");
            if let Some(snippet) = sources.snippet(span.file, span.start) {
                let _ = writeln!(out, "{snippet}");
            }
        }
        for label in &self.labels {
            let (line, column) = sources.line_col(label.span.file, label.span.start);
            // In another file than the primary place, its name too.
            let file = (sources.get(label.span.file))
                .filter(|_| self.primary.is_some_and(|at| at.file != label.span.file))
                .map_or(String::new(), |source| format!("{}:", source.name));
            let _ = writeln!(out, "   = {} (at {file}{line}:{column})", label.message);
        }
        for note in &self.notes {
            let _ = writeln!(out, "   = note: {note}");
        }
        if let Some(help) = &self.help {
            let _ = writeln!(out, "   = help: {help}");
        }
        out
    }

    /// A new error with no code, span, or labels yet; add them with the
    /// builder methods below.
    pub fn error(message: impl Into<String>) -> Self {
        Diagnostic {
            severity: Severity::Error,
            code: None,
            message: message.into(),
            primary: None,
            labels: Vec::new(),
            help: None,
            notes: Vec::new(),
            suggestions: Vec::new(),
        }
    }

    /// As [`Diagnostic::error`], but at warning severity.
    pub fn warning(message: impl Into<String>) -> Self {
        Diagnostic {
            severity: Severity::Warning,
            ..Diagnostic::error(message)
        }
    }

    /// Attach a stable code from [`codes`].
    pub fn with_code(mut self, code: &'static str) -> Self {
        self.code = Some(code);
        self
    }

    /// Set the primary span this diagnostic points at.
    pub fn at(mut self, span: Span) -> Self {
        self.primary = Some(span);
        self
    }

    /// Add a secondary labelled location.
    pub fn label(mut self, span: Span, message: impl Into<String>) -> Self {
        self.labels.push(Label {
            span,
            message: message.into(),
        });
        self
    }

    /// Attach a suggested fix.
    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Attach a supporting note.
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    /// Suggest one replacement. This never modifies source files.
    pub fn suggest(
        self,
        span: Span,
        replacement: impl Into<String>,
        applicability: Applicability,
    ) -> Self {
        self.suggest_edits(
            vec![SuggestionEdit {
                span,
                replacement: replacement.into(),
            }],
            applicability,
        )
    }

    /// The text with names as they were written: a macro's own local and a
    /// `let` that hides a name read above it have a mark (`x#1`, `x#s1`).
    fn with_written_names(mut self) -> Self {
        let labels = self.labels.iter_mut().map(|label| &mut label.message);
        let texts = std::iter::once(&mut self.message)
            .chain(labels)
            .chain(&mut self.help)
            .chain(&mut self.notes);
        for text in texts.filter(|text| text.contains('#')) {
            let mut parts = text.split('#');
            let mut written = parts.next().unwrap_or_default().to_string();
            for part in parts {
                let digits = part.strip_prefix('s').unwrap_or(part);
                let rest = digits.trim_start_matches(|c: char| c.is_ascii_digit());
                let is_name = |c: char| c.is_alphanumeric() || c == '_';
                let is_mark = rest.len() < digits.len()
                    && !rest.starts_with(is_name)
                    && written.ends_with(is_name);
                if is_mark {
                    written.push_str(rest);
                } else {
                    written.push('#');
                    written.push_str(part);
                }
            }
            *text = written;
        }
        self
    }

    /// Suggest an atomic multipart fix, such as moving metadata inside an impl.
    pub fn suggest_edits(
        mut self,
        edits: Vec<SuggestionEdit>,
        applicability: Applicability,
    ) -> Self {
        if !edits.is_empty() {
            self.suggestions.push(Suggestion {
                applicability,
                edits,
            });
        }
        self
    }
}

/// Collects diagnostics emitted while compiling. Stages push into this and
/// the CLI renders/counts at the end.
#[derive(Default)]
pub struct DiagnosticSink {
    /// Diagnostics in the order stages emitted them.
    diagnostics: Vec<Diagnostic>,
    /// Lint levels applied to each warning as it arrives, once configured.
    lints: Option<lints::LintLevels>,
    /// Source regions whose diagnostics all get a note, such as a macro's
    /// body: "in an expansion of `name!`".
    regions: Vec<(Span, String)>,
    /// Each macro expansion's call and macro name, indexed by
    /// [`Span::expansion`] - 1.
    expansions: Vec<(Span, String)>,
    /// Files whose diagnostics were reported before. See [`Self::silence`].
    silenced: std::collections::HashSet<FileId>,
    /// Warnings of code that is not checked yet. See [`Self::hold`].
    held: Vec<Diagnostic>,
    /// What to add to an unknown name. See [`Self::expect_unknown`].
    unknown: std::collections::HashMap<(FileId, u32, u32), Diagnostic>,
}

impl DiagnosticSink {
    /// An empty sink.
    pub fn new() -> Self {
        DiagnosticSink::default()
    }

    /// Record one diagnostic. Stages keep going after emitting, so that a
    /// single run reports as much as it can.
    pub fn emit(&mut self, mut diag: Diagnostic) {
        if let Some(primary) = diag.primary {
            if self.silenced.contains(&primary.file) {
                return;
            }
            if diag.code == Some(codes::UNKNOWN_NAME) && diag.help.is_none() {
                let name = (primary.file, primary.start, primary.expansion);
                if let Some(more) = self.unknown.remove(&name) {
                    diag.labels.extend(more.labels);
                    diag.help = more.help;
                    diag.suggestions.extend(more.suggestions);
                }
            }
            for (region, note) in &self.regions {
                let inside = region.file == primary.file
                    && region.start <= primary.start
                    && primary.end <= region.end;
                if inside && !diag.notes.contains(note) {
                    diag.notes.push(note.clone());
                }
            }
            // The invocations that produced the code, innermost first, as
            // rustc's "in this macro invocation".
            let mut id = primary.expansion;
            while let Some((call, name)) = self.expansions.get((id as usize).wrapping_sub(1)) {
                let message = format!("in this invocation of `{name}!`");
                if !diag
                    .labels
                    .iter()
                    .any(|l| l.span == *call && l.message == message)
                {
                    diag = diag.label(*call, message);
                }
                // A call was written before the expansion it makes.
                if call.expansion >= id {
                    break;
                }
                id = call.expansion;
            }
        }
        let diag = match &mut self.lints {
            Some(levels) => match levels.apply(diag) {
                Some(diag) => diag,
                None => return,
            },
            None => diag,
        };
        self.diagnostics.push(diag.with_written_names());
    }

    /// Add `note` to every diagnostic emitted from now on whose primary span
    /// lies inside `region`.
    pub fn note_inside(&mut self, region: Span, note: impl Into<String>) {
        self.regions.push((region, note.into()));
    }

    /// Record the next macro expansion, the call at `call` to the macro
    /// `name`; code it generates carries the returned [`Span::expansion`].
    pub fn record_expansion(&mut self, call: Span, name: impl Into<String>) -> u32 {
        self.expansions.push((call, name.into()));
        self.expansions.len() as u32
    }

    /// Drop what is emitted about `files` from now on, instead of the files given
    /// before: passes run again over modules that were compiled already.
    pub(crate) fn silence(&mut self, files: impl IntoIterator<Item = FileId>) {
        self.silenced = files.into_iter().collect();
    }

    /// Whether what is emitted about `file` is dropped.
    pub(crate) fn is_silenced(&self, file: FileId) -> bool {
        self.silenced.contains(&file)
    }

    /// Add the labels, help and fixes of `more` to an error that the name at
    /// `name` is unknown, if one is emitted.
    pub(crate) fn expect_unknown(&mut self, name: Span, more: Diagnostic) {
        self.unknown
            .insert((name.file, name.start, name.expansion), more);
    }

    /// Keep a warning until the code it is about is checked: next to an error
    /// (a misspelled read, say) it would not help, as in rustc.
    pub(crate) fn hold(&mut self, warning: Diagnostic) {
        self.held.push(warning);
    }

    /// Emit the held warnings, or drop them if there is an error. A denied
    /// lint is none: the code is sound.
    pub(crate) fn release_held(&mut self) {
        let held = std::mem::take(&mut self.held);
        let is_error = |d: &Diagnostic| {
            d.severity == Severity::Error
                && d.code.is_none_or(|code| lints::lint_of(code).is_none())
        };
        if !self.diagnostics.iter().any(is_error) {
            for warning in held {
                self.emit(warning);
            }
        }
    }

    /// Whether the variable declared at `span` is reported as unused, so that
    /// another lint need not say what follows from it.
    pub(crate) fn is_unused_variable(&self, span: Span) -> bool {
        (self.held.iter().chain(&self.diagnostics))
            .any(|d| d.code == Some(codes::UNUSED_VARIABLE) && d.primary == Some(span))
    }

    /// Drop every warning so far.
    pub(crate) fn keep_errors(&mut self) {
        self.diagnostics
            .retain(|diagnostic| diagnostic.severity == Severity::Error);
    }

    /// Apply lint levels from the command line and the source's directives
    /// to every warning emitted from now on (see [`lints`]). Unknown lint
    /// names and `forbid` conflicts are reported here.
    pub fn set_lint_levels(
        &mut self,
        command_line: Vec<(lints::Level, String)>,
        directives: Vec<lints::LintDirective>,
    ) {
        let (levels, problems) = lints::LintLevels::new(command_line, directives);
        self.lints = Some(levels);
        for problem in problems {
            self.emit(problem);
        }
    }

    /// Point each diagnostic from index `start` on at `span`: a check made
    /// on a substituted declaration reports where it was instantiated.
    pub fn relocate_from(&mut self, start: usize, span: Span) {
        for diagnostic in self.diagnostics.iter_mut().skip(start) {
            diagnostic.primary = Some(span);
        }
    }

    /// Drop each diagnostic from index `start` on that repeats an earlier
    /// one's location and message: a generic body re-checked for one
    /// instantiation reports again what it reported for every one.
    pub fn dedup_from(&mut self, start: usize) {
        let start = start.min(self.diagnostics.len());
        let mut seen: Vec<(Option<Span>, String)> = self.diagnostics[..start]
            .iter()
            .map(|d| (d.primary, d.message.clone()))
            .collect();
        let added = self.diagnostics.split_off(start);
        for diagnostic in added {
            let key = (diagnostic.primary, diagnostic.message.clone());
            if !seen.contains(&key) {
                seen.push(key);
                self.diagnostics.push(diagnostic);
            }
        }
    }

    /// Drop lints from now on whose primary span lies in `files`: dependency
    /// sources, whose lints their own compilation reports. Call after
    /// [`Self::set_lint_levels`].
    pub fn cap_lints_in(&mut self, files: impl IntoIterator<Item = FileId>) {
        if let Some(levels) = &mut self.lints {
            levels.cap_files(files);
        }
    }

    /// Everything emitted so far, in emission order.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Whether any diagnostic was an error, meaning no artifact should be
    /// produced.
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    /// How many errors were emitted, for the driver's closing summary.
    pub fn error_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count()
    }
}

// Keep code identities and embedded explanations in one catalogue.
macro_rules! diagnostic_codes {
    ($( $(#[$doc:meta])* pub const $name:ident: &str = $code:literal; )*) => {
        $( $(#[$doc])* pub const $name: &str = $code; )*

        /// Every declared diagnostic code, including reserved retired codes.
        pub const ALL: &[&str] = &[$($code),*];

        /// The self-contained reference page for a stable diagnostic code.
        pub fn explanation(code: &str) -> Option<&'static str> {
            match code {
                $($code => Some(include_str!(concat!("../docs/diagnostics/", $code, ".md"))),)*
                _ => None,
            }
        }
    };
}

/// Stable diagnostic codes. Filled in as each stage lands its checks.
///
/// Spec Stage 10 requires every diagnostic to carry a code, a main span, a
/// clear message, optional help, and related spans.
pub mod codes {
    diagnostic_codes! {
    // Errors
    /// A name that resolution could not find in any scope in view.
    pub const UNKNOWN_NAME: &str = "E-P001";
    /// Two declarations of the same name in one scope.
    pub const DUPLICATE_ITEM: &str = "E-P002";
    /// A value used where its type does not fit — including a width
    /// disagreement, since assignment and connection widths are strict.
    pub const TYPE_MISMATCH: &str = "E-P003";
    /// An assignment to an `in` port. Inputs are driven by the
    /// instantiator, never from inside the entity.
    pub const WRITE_TO_INPUT_PORT: &str = "E-P004";
    // E-P005 (MISSING_PORT_CONNECTION) retired: an unconnected input is not an
    // error — it holds its default value (§3.29). See `UNCONNECTED_INPUT` below.
    /// An attribute applied to a declaration kind its `attr`
    /// declaration does not list.
    pub const INVALID_ATTR_TARGET: &str = "E-P006";
    /// An attribute value whose type is not the one its
    /// `attr` declaration names.
    pub const INVALID_ATTR_VALUE_TYPE: &str = "E-P007";
    /// A method call with no matching inherent or trait method
    /// for the receiver's type.
    pub const INVALID_METHOD_CALL: &str = "E-P008";
    /// A match pattern that cannot apply to the scrutinee's type —
    /// a bit pattern against an enum, or a width that cannot line up.
    pub const INVALID_PATTERN: &str = "E-P009";
    /// Analogue syntax (`domain`, `across`/`through`, `'ddt`, layout
    /// attributes). Phase 1 rejects these deliberately rather than accepting
    /// them silently.
    pub const PHASE2_SYNTAX: &str = "E-P010";
    /// A `use` naming a module or item that does not exist.
    pub const UNRESOLVED_IMPORT: &str = "E-P011";
    /// A `let` binding without a type annotation (`let x = ...`): Phase 1 is
    /// type-strict — every binding declares its type (`let x: T [= ...]`).
    pub const MISSING_TYPE_ANNOTATION: &str = "E-P012";
    /// An entity instance declared with `const`. An entity is a hardware
    /// instance, not a compile-time value — declare it with `let`.
    pub const CONST_ENTITY_INSTANCE: &str = "E-P013";
    /// One signal driven from several parallel contexts whose type has no
    /// `impl Resolve` to fold them (spec 3.14) — e.g. two producers wired to
    /// one bus net. A resolved type (`Logic`) folds instead.
    pub const CONFLICTING_DRIVERS: &str = "E-P014";
    /// A function that recursed past the inline depth limit: hardware
    /// recursion must terminate at elaboration, so this has no finite circuit.
    pub const UNBOUNDED_RECURSION: &str = "E-P015";
    /// A qualified path or `use` that accesses a private declaration from a
    /// different source module.
    pub const PRIVATE_IMPORT: &str = "E-P016";
    /// An expression with no hardware form — a chained runtime index
    /// (`m[i][j]`) is the usual one. It lowered to an anonymous `Unknown`,
    /// which validation could only report as "the driver for `x` contains an
    /// Unknown", naming neither the expression nor its line.
    pub const UNSUPPORTED_EXPR: &str = "E-P017";
    /// The left of an assignment is not a place: `f(x) = v`. A target is a
    /// signal, a field, an index, a slice, or a concatenation of those.
    pub const INVALID_ASSIGN_TARGET: &str = "E-P018";
    /// A statement that cannot do anything: `x;`, `a + 1;`, a stray
    /// `continue;`. Only a call has an effect, so lowering's catch-all dropped
    /// every other shape without a word and a misspelled name compiled clean.
    pub const NO_EFFECT_STATEMENT: &str = "E-P019";
    /// An entity instantiated somewhere structural elaboration cannot reach:
    /// a `match` arm, a function body, or a behavioural (non-generate) `if`.
    /// Instances are gathered from an entity's root layer and from generate
    /// `for`/`if` only, so these used to vanish without a word.
    pub const INSTANCE_PLACEMENT: &str = "E-P020";
    /// A `let` initializer that is not a constant. An initializer is the
    /// signal's power-on value, folded at elaboration; one that reads another
    /// signal cannot be folded and was dropped, leaving the signal at its
    /// type's default with no word said.
    pub const NON_CONSTANT_INITIALIZER: &str = "E-P021";
    /// Retired: instance-array declarations now create every declared slot.
    /// Unwired slots use defaults (W-P021); invalid indices remain E-P003.
    /// Keep the diagnostic code reserved rather than reusing its meaning.
    pub const INSTANCE_NOT_ELABORATED: &str = "E-P022";
    /// A file requested by a compile-time `read<T>` initializer
    /// could not be opened, or its contents do not fit the declared target.
    pub const COMPILE_TIME_IO: &str = "E-P023";
    /// A private struct field or inherent method used outside the owning
    /// type's implementation domain, private entity state accessed through an
    /// instance, or an attempt to publish an entity method before
    /// cross-hierarchy calls have defined hardware semantics.
    pub const PRIVATE_MEMBER: &str = "E-P024";
    /// A public declaration whose signature contains a private nominal type.
    /// Such an API would be exported but impossible to name from its users.
    pub const PRIVATE_INTERFACE: &str = "E-P025";
    /// An inherent implementation violates the ownership/coherence rules:
    /// only the defining module may add inherent members to a nominal type. Or a
    /// trait impl's trait and types are all other packages'.
    pub const IMPL_COHERENCE: &str = "E-P026";
    /// A `process` appears outside an inherent entity implementation. Processes
    /// describe concurrent entity behavior; functions already provide a
    /// sequential scope for ordinary types and trait implementations.
    pub const PROCESS_PLACEMENT: &str = "E-P027";
    /// Retired: the migration scheduler's one-foreground-process restriction.
    /// Keep the code reserved; the fixed Process runtime schedules every CFG.
    pub const TEST_PROCESS_SCHEDULING: &str = "E-P028";
    /// An attribute binding or read names no declaration it can apply to
    /// (`attr keep for nothing = true;`, `ghost::keep`), or an objectless
    /// binding sits where there is no enclosing item to bind.
    pub const UNKNOWN_ATTR_OBJECT: &str = "E-P029";
    /// One attribute bound twice on one declaration. Unlike drivers, a later
    /// binding does not override an earlier one.
    pub const DUPLICATE_ATTR_BINDING: &str = "E-P030";
    /// A read (`x::name`) of an attribute that is neither bound on `x` nor
    /// declared with a default, so it has no value.
    pub const ATTR_WITHOUT_VALUE: &str = "E-P031";
    /// `#[...]` used for metadata. `#[...]` is reserved for compiler
    /// directives (`#[test]`); metadata is bound with `attr name for x = v;`.
    pub const METADATA_IN_DIRECTIVE: &str = "E-P032";
    /// A lint directive that would lower a level an enclosing `forbid` (or
    /// `-F`) set. `forbid` is `deny` that cannot be lowered (rustc E0453).
    pub const FORBIDDEN_LINT_LEVEL: &str = "E-P033";
    /// A lint directive that is not `#[level(lint, ...)]`, such as a bare
    /// `#[allow]` (rustc E0452).
    pub const MALFORMED_LINT_DIRECTIVE: &str = "E-P034";
    /// A macro invocation that cannot expand: no form matches its arguments,
    /// its body names no parameter, or expansions nest too deep.
    pub const MACRO_EXPANSION: &str = "E-P035";
    /// A `#[derive(..)]` that cannot be expanded: a trait other than `Eq` or
    /// `Ord`, or a generic newtype struct.
    pub const INVALID_DERIVE: &str = "E-P040";
    /// A misused compiler hook: `attr lang` bound outside `core`/`std`,
    /// naming nothing, or one role bound twice; or `extern "intrinsic"`
    /// outside `core`.
    pub const LANG_ITEM: &str = "E-P036";
    /// A type attribute (`attr integers: integer = self::high + 1;` in an
    /// implementation) that is not a shape fact: its value reads something
    /// other than `self`'s attributes and constants, or its name is taken.
    pub const INVALID_TYPE_ATTR: &str = "E-P037";
    /// A testbench function that calls itself, directly or through others,
    /// and writes a parameter whose argument is a signal or storage place: a
    /// frame copies written parameters back on return, to locals only. Other
    /// recursion runs (a shared native copy for a body that is one value, a
    /// runtime frame stack otherwise).
    pub const RECURSIVE_CALL: &str = "E-P038";
    /// A `match` *expression* that does not cover every value of its
    /// scrutinee: it has no value to produce for the rest. (A non-exhaustive
    /// statement is the W-P007 lint.)
    pub const NON_EXHAUSTIVE_MATCH_VALUE: &str = "E-P039";
    /// The retired apostrophe attribute accessor; attributes now use `::`.
    pub const RETIRED_ATTRIBUTE_ACCESS: &str = "E-P041";
    /// Postfix array types now use `[T; N]`, or `Family<N>` for vector bounds.
    pub const RETIRED_ARRAY_SUFFIX: &str = "E-P042";
    /// Vector-family syntax (`Word<8>`) on a struct that does not declare
    /// `#[vector]`, or `#[vector]` on a declaration that is not a newtype
    /// over an array.
    pub const VECTOR_FAMILY: &str = "E-P043";

    // Warnings
    // W-P001 retired: parallel drivers are legal when their type implements
    // `Resolve`, and otherwise are the E-P014 `CONFLICTING_DRIVERS` error.
    /// A combinational path that does not assign on every route, so
    /// the target must hold its previous value — inferred storage where none
    /// was asked for.
    pub const POSSIBLE_LATCH: &str = "W-P002";
    /// A declared signal nothing reads.
    pub const UNUSED_SIGNAL: &str = "W-P003";
    /// A declared parameter nothing uses.
    pub const UNUSED_PARAM: &str = "W-P004";
    /// A `use` whose name is never referenced.
    pub const UNUSED_IMPORT: &str = "W-P005";
    /// A match arm fully covered by earlier arms.
    pub const UNREACHABLE_MATCH_ARM: &str = "W-P006";
    /// A match that does not cover every value of the
    /// scrutinee's type and has no wildcard arm.
    pub const NON_EXHAUSTIVE_MATCH: &str = "W-P007";
    /// An enum-valued operand compared to a bare integer literal, which
    /// compares its discriminant rather than a source value/variant literal.
    pub const SUSPICIOUS_LOGIC_COMPARE: &str = "W-P008";
    /// A reset checked through an edge helper instead of its asserted level.
    pub const SUSPICIOUS_RESET: &str = "W-P009";
    /// A combinational cycle with no register in it, which has
    /// no settled value and makes the delta-cycle loop oscillate.
    pub const COMBINATIONAL_LOOP: &str = "W-P010";
    /// An `out` port that is never driven inside its entity.
    pub const UNDRIVEN_OUTPUT: &str = "W-P011";
    /// A sub-instance `in` port left unconnected — it holds its default value
    /// (§3.29) rather than being an error (an unconnected input is just
    /// undriven; "always initialized, may be undriven").
    pub const UNCONNECTED_INPUT: &str = "W-P012";
    /// A signal assigned unconditionally twice in one block: the earlier
    /// assignment can never be observed (drivers in a context override).
    pub const DEAD_ASSIGNMENT: &str = "W-P014";
    /// An attribute `std::attrs` declares and resolution accepts, but which no
    /// stage reads: writing it has no effect and nothing else would say so.
    pub const UNIMPLEMENTED_ATTR: &str = "W-P015";
    /// A struct literal that names only some of the type's fields. The rest
    /// take their default, which is usually intended — but silently, and a
    /// literal is also where a field is most often forgotten.
    pub const INCOMPLETE_STRUCT_LITERAL: &str = "W-P016";
    /// A lint directive or `-A`/`-W`/`-D`/`-F` flag names no lint.
    pub const UNKNOWN_LINT: &str = "W-P017";
    /// Two match ranges that share exactly one endpoint (`0..10`, `10..20`),
    /// usually an off-by-one: siox ranges include both ends.
    pub const OVERLAPPING_RANGE_ENDPOINTS: &str = "W-P018";
    /// A loop in hardware whose bound is not a constant: it simulates as a
    /// procedural process, but has no RTL form.
    pub const NON_CONSTANT_LOOP_BOUND: &str = "W-P019";
    /// Retired: `T::new()` on a type that declares no `new` built the
    /// default with this warning; it is now E-P001, `T::default()` being
    /// the default constructor.
    pub const RENAMED_DEFAULT: &str = "W-P020";
    /// A slot of an instance array wired element by element that no
    /// construction and no port write reaches: it is built, and simulates on
    /// its default inputs.
    pub const UNWIRED_INSTANCE: &str = "W-P021";
    /// Retired: vector bounds in square brackets now produce E-P042.
    /// Kept so the `deprecated_syntax` lint name still parses.
    pub const DEPRECATED_SYNTAX: &str = "W-P022";
    /// A variable nothing reads: a `let` of a function or process, a value
    /// parameter, a name a pattern binds or a loop variable.
    pub const UNUSED_VARIABLE: &str = "W-P023";
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_has_a_unique_self_contained_explanation() {
        let mut seen = std::collections::HashSet::new();
        for code in codes::ALL {
            assert!(seen.insert(code), "duplicate diagnostic code {code}");
            let page = codes::explanation(code).expect("every code has an explanation");
            assert!(
                page.starts_with(&format!("# {code}:")),
                "wrong page for {code}"
            );
            assert!(page.contains("## Example"), "missing example for {code}");
            assert!(page.contains("## How to fix"), "missing fix for {code}");
        }
        assert!(codes::explanation("E-P000").is_none());
        assert!(codes::explanation("").is_none());
    }

    /// The caret row must line up with the text row, including the gutter that
    /// carries the line number. Both the compiler's diagnostics and a runtime
    /// failure in a generated executable render through this, so a drift here
    /// misaligns both.
    #[test]
    fn a_snippet_puts_the_caret_under_its_column() {
        let mut sources = SourceMap::new();
        let text = "module m;\nlet value = 1;\n";
        let file = sources.add("t.siox", text);
        // The `=` on line 2 is at column 11.
        let offset = text.find('=').unwrap() as u32;
        let snippet = sources.snippet(file, offset).expect("a snippet");
        let rows: Vec<&str> = snippet.lines().collect();
        assert_eq!(rows.len(), 3, "blank, text and caret rows: {snippet}");
        assert!(rows[1].contains("let value = 1;"), "{snippet}");
        let column = rows[2].find('^').expect("a caret");
        assert_eq!(
            rows[1].as_bytes()[column],
            b'=',
            "the caret should sit under the column it names:\n{snippet}"
        );
    }

    /// A tab is one column to `line_col` but renders wider, so it has to be
    /// carried into the caret row or every line indented with tabs misaligns.
    #[test]
    fn a_tab_indent_is_carried_into_the_caret_row() {
        let mut sources = SourceMap::new();
        let text = "\t\tvalue = 1;\n";
        let file = sources.add("t.siox", text);
        let offset = text.find('v').unwrap() as u32;
        let snippet = sources.snippet(file, offset).expect("a snippet");
        let caret = snippet.lines().nth(2).expect("a caret row");
        let indent = &caret[caret.find('|').unwrap() + 2..];
        assert_eq!(
            indent, "\t\t^",
            "tabs should be reproduced, not replaced by spaces: {caret:?}"
        );
    }

    /// Every offset, those past the end too, has the line and column that counting gives.
    #[test]
    fn line_starts_agree_with_counting() {
        for text in ["", "\n", "a", "a\n", "\n\nab\r\nc\n\n", "é\nx"] {
            let mut sources = SourceMap::new();
            let file = sources.add("t.siox", text);
            for offset in 0..text.len() as u32 + 2 {
                let before = &text.as_bytes()[..text.len().min(offset as usize)];
                let line = before.iter().filter(|byte| **byte == b'\n').count();
                let column = before.iter().rev().take_while(|byte| **byte != b'\n');
                assert_eq!(
                    sources.line_col(file, offset),
                    (line as u32 + 1, column.count() as u32 + 1),
                    "{text:?} at {offset}"
                );
            }
        }
    }

    /// A span whose file is not in the map has nothing to show.
    #[test]
    fn an_unknown_file_has_no_snippet() {
        let sources = SourceMap::new();
        assert!(sources.snippet(FileId(7), 0).is_none());
    }
}
