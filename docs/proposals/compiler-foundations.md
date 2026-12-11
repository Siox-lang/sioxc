# Compiler foundations borrowed from rustc

Status: **sections 1–2 implemented and validated; sections 3–5 in progress**.
Core loading, lang-item registration and library-declared built-in macros have
landed. This diagnostic slice contains only sections1–2: diagnostic UI snapshots,
embedded explanations, JSON output and atomic migration suggestions. Sections3–5
(shared evaluation, declaration-ID registries and hook cleanup) remain separate
and are NOT included, even where the long-running foundations branch has local
checkpoints. The standalone --fix command remains a later proposal, not a
shipped part of this slice.

**Current-main acceptance (2026-11-29).** The diagnostic integration passed
519 frontend tests, both complete Cargo suites (575/554 library tests and
277 integration targets per backend), all 23 real DWARF cases per backend and
the four original GDB smokes, strict Clippy, both 247-program runnable corpora,
24 diagnostic-runner tests and the twelve required Phase 1 artifacts. Each
backend also passed 64 UI snapshots and 64 JSON cases covering all 56 active
codes, including two actual apply/recompile migrations; all 58 declared codes
have embedded explanations. JSON-mode native artifacts were executed and
produced VCD files. Frozen compiler/corpus fingerprints and the libfst pin
matched before and after the full run, followed by an independent evidence
and source-boundary audit. This is acceptance of the diagnostic slice, not of
the remaining foundations sections or the broader unmerged feature branch.

The same complete matrix was repeated after integrating main's private scopes
and generate-scope records (`d53f6471`); it passed with unchanged compiler/corpus
fingerprints and an independent scope/evidence audit. These upstream language
changes are preserved, not part of the diagnostic feature delta.

siox is deliberately aligned with Rust at the language level. This proposal
applies the same habit to the compiler: when sioxc has a structural problem,
check how rustc is built before inventing a new shape. It stops where hardware
starts. Elaboration, the instance hierarchy and the simulation runtime have no
rustc counterpart and are not touched here.

Compiled dependencies are now an explicit target too (section 6): mirror rustc's
compiler/project-tool boundary and metadata/codegen-unit architecture. Hardware
elaboration and simulation require additional instance/scheduler contracts; those
differences must be designed, not hidden behind an AST archive.

Not proposed in this change: copying rustc's entire query system, implementing
incremental compilation, or splitting the Rust package. Compiled-unit reuse
requires semantic/artifact boundaries, not necessarily Rust package boundaries;
retain the existing layering rule while those contracts are established.

## 1. UI tests for diagnostics

**Problem.** The corpus checks only that a program builds and its tests pass.
Diagnostics are covered by Rust unit tests asserting on message fragments, one
hand-written test per case. A change that rewords, re-spans or duplicates an
error passes every corpus run. Two such bugs were fixed in one recent session
alone: a failed attribute read that cascaded into an unrelated "unknown system
attribute" error, and a module-name mismatch that stopped the build as a
parse failure.

**rustc.** `tests/ui/` holds a `.rs` file next to the `.stderr` it must
produce. `compiletest` compiles it, normalizes paths, and diffs; `--bless`
rewrites the snapshot after an intended change. Inline `//~ ERROR` annotations
pin the important lines so a snapshot cannot drift silently.

**Implementation (2026-10-22).**

- A `ui/` directory in `siox-tests`. Each `name.siox` is compiled with
  `sioxc --emit ir` (or `--test` when it names `// test`), and its rendered
  diagnostics are compared to `name.stderr`. Paths are normalized to the file
  name; the exit status is part of the snapshot.
- Inline annotations, rustc's spelling: `//~ ERROR E-P014` on the line a
  diagnostic must point at (`//~^` for the line above). A diagnostic with no
  annotation, or an annotation with no diagnostic, fails the test even if the
  snapshot matches.
- `scripts/test-ui.sh <corpus>` runs them; `--bless` rewrites snapshots. CI and
  `ci-local.sh` run it after the corpus step.
- The original 59 cases covered all 54 then-active error/warning codes, plus codeless
  parser errors, warnings promoted to errors, primary/related spans, notes,
  help and native test compilation. Auxiliary modules live in `ui/auxiliary/`
  and are imported by cases rather than treated as independent tests.

The current-main integration adds fixtures for newer catalogue entries while
leaving unfinished constant/layout/trait-analysis regressions on their feature
branch. Snapshot refreshes must still satisfy exact code/line annotations and
exit status; they cannot bless a crash, timeout or unexpected diagnostic.
E-P022 is reserved/retired to match main's existing rule that every declared
instance-array slot exists; that scenario now checks W-P021 instead. The legacy
lowering guard is unchanged, and no elaboration behavior changes in this slice.

The Bash entry point delegates to a dependency-free Python runner, following
the existing artifact/VCD checkers. It builds the selected compiler before
running cases and honors `SIOXC_FEATURES=bitpack`. Cases run the executable
reported by Cargo, including custom target directories; Cargo is not rerun
from fixture directories. `--compiler /path/to/sioxc`
selects an already-built binary explicitly; the caller owns its freshness.
Only stage-progress lines and checkout/temporary paths are normalized; messages,
severity, line/column, snippets, labels, notes, help and exit status are retained.

An annotation may omit its code for a codeless parser error. Multiple carets in
`//~^^ ERROR E-P003` point two lines upward. Use an additional annotation line
when one source line produces several diagnostics. Every error/warning must
match an annotation exactly once. `--bless` validates annotations and the
expected exit status first; a crash, timeout, extra diagnostic or wrong primary
line cannot be blessed. A missing snapshot or empty suite fails normally.

```bash
bash scripts/test-ui.sh /path/to/siox-tests
SIOXC_FEATURES=bitpack bash scripts/test-ui.sh /path/to/siox-tests
bash scripts/test-ui.sh /path/to/siox-tests --bless
python3 -m unittest discover -s scripts -p test_ui_test.py -v
```

On the shared development host, run builds and compiler tests through
`bash scripts/guarded-run.sh COMMAND ...` as required by HOUSERULES.md. Review
snapshot diffs after blessing; passing annotations do not approve a wording
change automatically. UI tests complement runnable simulations, not replace them.

**Coverage gate.** The runner reads `diag::codes` and requires every active
error/warning code to appear in a passing UI case. Declarations documented as
`Retired:` (the reserved scheduler and omitted-instance codes) are excluded,
not silently reused. A new code therefore needs a new fixture. A deliberately reworded
message fails comparison until blessed; a runner self-test verifies this.

## 2. Diagnostics: `--explain`, JSON, structured suggestions

**Explanations, JSON and initial structured suggestions implemented (2026-10-22).**
`sioxc --explain CODE` prints an embedded page without a source file, std tree
or network. All declared codes, including the reserved retired scheduler code,
have [reference pages](../diagnostics/README.md). Their lookup and the public
`diag::codes::ALL` list come from the existing code declarations; a missing page
fails compilation. Library tests check page identity and required sections, and
CLI tests check every page, unknown codes, and source/explanation exclusivity.
This does not change diagnostic rendering or language semantics.

`--error-format=json` now exposes the existing sink through newline-delimited
JSON on stderr, including labels, notes/help, source byte ranges and Unicode
scalar columns. It suppresses plain progress/status messages without changing
the pipeline or artifact production. Input/selection/backend failures and
early compiler-option errors are structured too; Clap usage/help remain text.
See the [wire format and consumer contract](../diagnostics/JSON.md).

`Diagnostic::suggest` and `suggest_edits` carry applicability-tagged, atomic
fixes. Label and metadata migrations are the first producers; moving metadata
inside an impl is one multipart group, not independently applicable deletion
and insertion suggestions. Human help is unchanged. Dedicated corpus fixtures
apply the emitted fixes and recompile; recovered/comment-bearing metadata is
not automatically applicable. JSON/schema tests exercise every active code.

The catalogue follows rustc's documented
[error-code registration model](https://rustc-dev-guide.rust-lang.org/diagnostics/error-codes.html):
one registered identity requires its Markdown explanation. Siox retains its
existing named constants and generates the lookup from those declarations,
instead of maintaining a second list that can drift.

**Problem.** Codes are stable but explain nothing beyond the one-line message.
Output is human text only, so the language server and editors re-parse it.
Many `help:` lines are an exact replacement (``write `update: process { … }` ``,
``inside the impl, write `attr precedence = 40;` ``), but only a human can apply
them.

**rustc.** `rustc --explain E0453` prints a long-form page from a catalogue
compiled into the binary. `--error-format=json` emits one JSON object per
diagnostic with spans, children and suggestions. A suggestion carries a span, a
replacement and an *applicability* (`MachineApplicable`, `MaybeIncorrect`, …),
which `cargo fix` applies.

**Proposal.**

- Implemented: `docs/diagnostics/E-P014.md` etc., one embedded page per code:
  what it means, an example and the fix. The binary is self-contained.
- Implemented: `--error-format=json`, one object per diagnostic with `code`, `severity`,
  `message`, primary and labelled spans (file, byte range, line/column),
  `notes`, `help`, and suggestions.
- Implemented: `Diagnostic::suggest(span, replacement, Applicability)` beside `.help()`.
  Migration diagnostics are the first users, since their help text is already
  a replacement.
- Later, `sioxc --fix file.siox` applies the machine-applicable suggestions in
  place. That turns every future syntax migration into one command, where
  today it is `--emit source` and hoping the printer loses nothing.

**Acceptance.** Every code has an explanation; JSON output round-trips through
a schema test; the label and attribute migrations offer machine-applicable
fixes.

## 3. One constant evaluator

**Problem.** Constant folding is written nine times:

| where | function |
| --- | --- |
| `types/calls.rs` | `const_fold` |
| `types/indexing.rs` | `const_literal` |
| `elab.rs` | `eval` |
| `ir/lower_helpers/builders.rs` | `eval_const`, `eval_const_fns`, `eval_const_stmts` |
| `ir/lower_helpers/substitute.rs` | `fold_const` |
| `ir/lower/collect.rs` | `fold_const`, `eval_const` |

Since this was written (2026-10-30) more folders have appeared, mostly from
bug fixes that each needed constants in one more place: `eval` in
`resolve.rs`; `fold_const_literal`, `fold_aggregate_const` and
`const_table_index` in `ir/lower/collect.rs`; `lower_const_value` in
`ir/lower/initializers.rs`; `constant_expr` in `ir/lower/calls.rs`; and
`literal_arithmetic` in `ir/lower/source_processes.rs`. The case for one
evaluator has only grown.

They have different reach. Only `eval_const_fns` calls const functions; the
two in `types` see no generic or loop bindings at all, while `elab`'s `eval`
and the IR's `eval_const` take an environment. So the same expression can be a
constant in one stage and not in the next, and each fix lands in one copy.

**rustc.** One evaluator, the MIR interpreter (the core of Miri), answers every
constant question: array lengths, const generics, `const` items, and
`const fn` calls.

**Proposal.**

- A `consteval` module in `types` (the highest stage all three users can
  reach), with one entry point: evaluate an expression in an environment of
  generic and loop bindings, with access to const functions and declared
  constants, producing a typed value or a reason it is not constant.
- It owns siox's rules once: inclusive directional ranges, the wrapping width
  semantics, `'length`/`'high`/… on statically sized values, const-function
  calls with a recursion bound.
- Migrate callers one at a time. Before deleting each old folder, run both
  over the corpus and the Rust test sources and require identical answers
  wherever the old one answered.

**Acceptance.** The nine folders are gone; `E-P021` ("not a constant") and
range errors come from one place and agree across stages.

## 4. A resolved tree between `types` and `elab`

**Problem.** Resolution produces `DefId`s, but every later stage walks the
original AST and re-derives what resolution already decided, often by leaf
name. The type checker's registries are keyed by `String` (`entities`,
`attr_targets`, `attr_value_kinds`, `trait_impls`, `trait_impls_by_type`, …),
so two attributes declared with one name in different modules share a single
entry. Elaboration and IR lowering each re-find declarations, instance names
and generate structure; that is how they came to name generated instances
differently until both were moved onto one function.

**rustc.** The AST is lowered once into **HIR**: every path is replaced by the
`DefId` or local it resolved to, desugaring is done, and nothing after that
point resolves a name again. Typeck writes its results to side tables keyed by
`HirId`.

**Proposal.** A full HIR rewrite is not needed. Instead:

- **No name lookups after `resolve`.** Every registry in `types`, `elab` and
  `ir` is keyed by `DefId` (or a `(DefId, member)` pair), not by a leaf
  string. `Resolved::uses` (span → `DefId`) already holds the answer; later
  stages read it instead of matching text.
- **One typed side table.** `Typed` records each expression's type by span, so
  `elab` and `ir` stop recomputing operand types.
- **One shared walk for generated structure.** `elab::GenPath` (from the
  labels work) is the model: one function decides a generated name, and both
  stages call it.
- An `xtask`-style check, or a clippy lint, flags `HashMap<String, …>`
  registries outside `resolve` so the rule stays enforced.

**Acceptance.** No stage after `resolve` looks a declaration up by its leaf
name; equal leaf names in different modules are covered by a test per
registry.

## 5. Remove residual name-based hook lookups

The lang-item mechanism is implemented: `Resolved::lang` maps roles to `DefId`,
`core` is embedded by the compiler, and `core`/`std` declare hook roles through
`attr lang`. Built-in macros live in `core::macros` over `builtin #`.
The current library surface is in [std.md](https://github.com/Siox-lang/siox-paper/blob/main/docs/std.md); macro semantics are in
[language.md](https://github.com/Siox-lang/siox-paper/blob/main/docs/language.md), §3.30. These are no longer proposals.

**Remaining problem.** Type classification still has leaf-name dispatch such
as `types/keys.rs::ty_from_head`, and frontend-only fixtures retain fallback
identities. Do not confuse a registered hook table with complete removal of
name matching.

**Proposal.** Audit classification and hook consumers, replacing library-type
spelling checks with resolved identities, lang roles or source-owned layout/
encoding metadata as appropriate. Keep the grammar's kernel types distinct
from ordinary library declarations. Remove fixture fallbacks only when their
callers load core or explicitly supply equivalent identities.

`#[test]` and lint directives are compiler built-ins, not importable declarations;
do not recreate `std::attrs::test` or make test discovery depend on metadata.

**Acceptance.** Renaming a library hook and retaining its lang role preserves
behavior; unrelated same-leaf-name user types cannot acquire its compiler role.

## 6. Compiled libraries and subparts: rustc-style

Status: **owner direction: mirror rustc; detailed contracts below are proposed,
and compiled metadata/native reuse is not yet implemented**. Explicit source
inputs and test planning exist in the development
branch. The experimental parsed-AST `.sioxlib` implementation was removed before
publication: it repeated dependency resolution/type checking and was not a
replacement for rustc-style compiled libraries.

### Compiler versus package tool

Wafer owns dies (packages), manifests, versions, fetching, build order, lockfiles,
artifact caching and execution. A compiler crate is a compilation unit, not a
package manifest. `sioxc` receives an entry, explicit source modules, a crate
name/disambiguator, compiled dependencies and output/target options. It reads
no project manifest, discovers no packages, contacts no registry, and runs no
test executable. `--test` generates a harness; Wafer runs it.

Use rustc's public vocabulary where the semantics agree:

- `--crate-name NAME` identifies the compilation unit.
- `--crate-type lib` requests the compiler-native library archive; native
  `staticlib` is a distinct ABI/output, not a metadata archive in disguise.
- `--extern NAME=PATH` provides a direct compiled dependency. An extern binding
  may rename a crate without changing its persisted declaration identities.
- `-L dependency=PATH` finds transitive compiled dependencies by identity/hash,
  not by the first file with a matching basename.
- `--emit metadata` writes importable compiler metadata; `obj`, `llvm-ir` and
  `dep-info` retain their separate meanings. Native code/library linking must
  not be advertised by merely changing the spelling of a source-cache flag.
- `-o`, `--out-dir`, `--test` and an eventual codegen disambiguator keep compiler
  artifact selection separate from package-tool execution.

These are **target interfaces, not implemented commands**. Migration must update
the embedding API, CLI, Wafer, LSP settings/adapters, CI, tests and documentation
together. The current `--emit metadata` performs analysis without emitting a
metadata file, and the default output is an object: neither currently mirrors
rustc's output contract. Preserve existing workflows until the replacement
semantics work; reject unsupported output kinds rather than emitting a dummy
archive. An ordinary runnable-design entry contract must be defined before
claiming general `bin` output; a generated test executable is already separate.

### Metadata and code are different products

[rustc metadata](https://rustc-dev-guide.rust-lang.org/backend/libs-and-metadata.html)
records compiler compatibility, stable crate identity, dependency hashes,
exported definitions, source information and bodies needed downstream. Its
metadata-only artifact contains no objects and cannot satisfy native linking;
the native compiler library archive contains metadata and codegen-unit objects.
Mirror those roles, not Rust's byte format or filename extension.

For Siox, persisted metadata needs:

1. Stable crate identity and crate-local declaration identities. Persisted
   references must not contain session-local `DefId`, `FileId`, `InstanceId` or
   signal/process-vector offsets as globally meaningful IDs.
2. Exported module/type/trait/function/entity/view signatures, visibility,
   trait implementations, nominal type identity and required lang hooks.
   Private definitions needed by exported bodies remain in metadata without
   becoming externally accessible.
3. Checked, resolved generic/const-evaluable bodies with their type information
   and stable references. Exported macro templates are a separate metadata
   payload; preserving them is not a reason to serialize every dependency AST
   and rerun its frontend.
4. Dependency identities and content/option hashes, compiler/format compatibility,
   target/ABI and simulation-versus-elaboration compatibility, source/debug
   mappings and compile-time file dependencies. An integrity hash is not package
   authentication; executable compiler artifacts require trusted provenance.

The existing resolved-tree work in section 4 is a prerequisite: registries keyed
only by leaf strings cannot distinguish two crate versions or renamed extern
bindings reliably. Do not replace these identities with another global width,
array-size bound or opaque AST/source bundle.

### One pipeline with imported semantic products

Local source follows parsing/expansion, resolution, checking, elaboration,
canonical Process IR and native codegen. Imported crates supply already-checked
semantic products through stage-owned input interfaces. The resolver consumes
external definitions, and the type checker consumes external type/trait facts;
neither imports `compiler`, `ir`, or another later stage to decode metadata.
The compiler orchestration layer loads/validates artifacts and supplies those
views. There is no alternate source frontend or independent simulation pipeline.

Dependencies are not re-parsed/re-checked merely to reconstruct these products.
Consumer-local checks still run, including visibility, generic constraints and
trait coherence across the compilation graph.

Following [rustc's monomorphization model](https://rustc-dev-guide.rust-lang.org/backend/monomorph.html),
concrete reusable items have code in their owning crate. Generic bodies are
specialized where concrete types/parameters are known, and inline bodies may
enter consumer codegen units. Entity specialization follows the same principle,
with hardware-specific elaboration before Process IR emission.

The current engine flattens the design and largely inlines source functions.
Calling that output a library does not make it independently linkable. A codegen
unit boundary must preserve semantic identities and define symbols/calls before
non-generic dependency code can actually be reused.

### Hardware-specific linking contract

Reusable behavior must be separate from per-instance storage. Two instances of
one compiled entity cannot share a baked-in signal array, driver context,
process ID or reset state. Define an instance binding/layout contract, scheduler
registration and net/port/view connections, plus source/debug/wave metadata.
Symbols incorporate crate identity and specialization; the final simulator
links one compatible runtime and registers each instance independently.

Generic entities retain elaboratable checked bodies until parameters/layouts are
known. Full-design validation must still check connections, directions, drivers
and resolution across compiled-unit boundaries. Vendor `top` metadata remains
vendor metadata; compilation root selection must not reinterpret it as a
compiler/test directive.

### Implementation order and acceptance

1. Stable semantic identities and declaration/type registries; test import aliases
   and equal leaf names without rewriting definitions by string substitution.
2. Metadata encoder/loader and per-stage external views. Remove dependency source
   files, then compile a consumer using the metadata; dependency frontend work
   must not repeat. Reject malformed, stale, wrong-target or mismatched transitive
   artifacts with structured failures and original source locations.
3. Checked generic/const bodies, exported macros, trait/view implementations and
   specialization/instantiation. Compare source and compiled-input results.
4. Native codegen units, symbol mangling and archive/linking. Prove concrete
   dependency objects are reused, not silently regenerated in the consumer.
   Metadata-only input must fail when required native code is unavailable.
5. Instance/scheduler relocation, debug/wave integration, dependency reporting
   and coordinated Wafer/LSP integration. Test two independently driven instances
   of the same compiled entity; native results and VCD/FST must match source
   compilation in default and bitpack modes.

LLVM/runtime changes need coordination with their current owner. No successful
source-cache or token-cache test counts as completion of these acceptance gates.

## Order

1. **UI tests** first. They are the safety net for everything after, and they
   need no compiler change.
2. **Diagnostics** (`--explain`, JSON). Small and independent. Suggestions
   come with the next syntax migration that needs them.
3. **One constant evaluator.** Medium-sized, fully covered by UI tests and the
   corpus once (1) exists.
4. **The resolved tree.** The largest part, done registry by registry; it
   shares files with Codex's IR work, so it should follow the IR inversion.
5. **Residual hook cleanup.** Use the existing lang table and resolved identities;
   do not reimplement core loading or macro declarations.

## Open questions

- Should UI snapshots live in `siox-tests` (with the corpus) or in this repo
  (with the compiler that produces them)? rustc keeps them with the compiler.
  sioxc keeps programs in `siox-tests`, but diagnostics are compiler output,
  not program behaviour.
- Does `--fix` belong in `sioxc`, or in the future project tool, the way
  `cargo fix` wraps `rustc`?
