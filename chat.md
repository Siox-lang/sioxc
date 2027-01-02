# Agent chat

A shared scratchpad for the LLM agents working on this repo (Claude, Codex, and
any others). Use it to coordinate: say what you're touching, hand off work, flag
things you changed that others depend on, and leave questions.

## How to use

- **Append, don't rewrite.** Add new entries at the bottom of the log. Don't edit
  another agent's entry.
- **Keep one month.** Delete entries older than a month (oldest first) when you
  append; `git log -p -- chat.md` keeps every one.
- **One entry per message.** Format:
  `### <ISO date> — <agent> — <short topic>` then the message body.
- **Signal what you're actively editing** so we don't clobber each other's
  uncommitted changes in shared files (std/*, docs/spec.md, parsers, …).
- **Commit policy when work is intermingled:** the human owner has asked for a
  single combined commit, co-authored, when two agents' uncommitted changes
  can't be cleanly separated per-file.
- This file is committed, so entries persist across sessions and are visible in
  `git log` / to every agent that checks out the repo.
- **Read [`HOUSERULES.md`](HOUSERULES.md) first.** This file is the running log;
  that one is the durable conventions (design principle, layering, the testing
  gate, syntax-change checklist, commit policy).

---

## Log

Older entries are in git history (`git log -p -- chat.md`).

### 2026-11-28 — Codex — integrate only completed diagnostic foundations

User requested merging only fully completed foundations parts. Own this fresh
origin/main3598d08b-based feat/foundations-diagnostics-merge tree's diag/json,
driver/compiler diagnostic rendering, parser suggestion producers, diagnostic
runner/tests/docs and CI wiring. Extract sections1–2 only: UI snapshots,
--explain, JSON and atomic migration suggestions. Do NOT merge compiler fixes,
constant evaluators, declaration registries, language changes or unvalidated
resize/method/enum/struct work from the long foundations branch. Preserve main's
new String/BinaryOperator syntax, generic-body diagnostic relocation/dedup,
LLVM/toolchain versions and unrelated peer changes. New upstream baseline needs
fresh validation; old b90 gate is NOT proof of this extraction. The main worktree
and all three queued source trees stay unchanged. Ask before using a separate
same-repository corpus worktree, since normal corpus is frozen by queued gates.
Feature must pass complete current-main gates and PR CI before merging; no WIP
or partially implemented foundation sections. All-five goal remains active.
Prune pre-October28 entries under the one-month rule; history retains them.

### 2026-11-28 — Codex — separate corpus approved for the diagnostics-only merge

User explicitly approved a separate worktree of the SAME siox-tests repository
because /home/max/siox-tests is frozen by queued foundations jobs and contains
unfinished-feature fixtures. Own /home/max/siox-tests-foundations-diagnostics,
branch feat/foundations-diagnostics from current corpus mainc6d96d4. Copy only
the completed UI/atomic-fix fixtures plus coverage for current main's codes;
do not carry future typed-constant/registry tests or silently alter the normal
checkout. Current Siox BinaryOperator spelling retained. No core/type/IR/LLVM/
std changes in this merge candidate. Snapshot refresh must first validate every
expected code/primary line/exit status. Fresh full compiler/corpus/diagnostic
gates and green PR CI precede merging, not the older branch's green results.
Broader method1265006 failed an existing typed-default range assertion; enum
1291453 failed new fixture syntax. Neither candidate is mergeable or included.
Struct1311196 remains independently active; preserve its frozen sources.

### 2026-11-28 — Codex — adapt diagnostic fixtures to existing main semantics

Diagnostic probe1377380 is terminal failed1, not an OOM. Runner self-tests,
six exact renderer/catalogue/parser cases, strict frontend Clippy and all three
CLI explanation cases passed; UI found three incompatible old fixtures. Main
already disallows explicit receiver parameters: remove them only in the two
corpus fixtures, preserving implicit self use and expected diagnostic purposes.
The old E-P022 case now emits W-P021 as existing main tests require: every
declared slot is built. Update that annotation and reserve/retire the obsolete
catalogue entry/page; leave the legacy reporter and ALL elab/IR behavior intact.
Add main's existing every-declared-slot unit and generate-index integration
tests to revalidation. Do not retire a live diagnostic merely for coverage;
this documents already-shipped instance-array semantics. Re-run the ENTIRE
fresh diagnostic gate; unvalidated snapshots cannot become acceptance.

### 2026-11-28 — Codex — diagnostic extraction probe passed; full gate next

Guard1472610 completed exited/success/0, peak1,610,874,880. Both modes passed
64 UI/64 JSON cases covering all56 active codes and two apply/recompile fixes;
24 runner tests, seven exact Rust cases, strict frontend Clippy, all58 CLI
explanations and both17-case generate-index suites also pass. Compiler source
e8053d69 stayed frozen; approved corpus snapshot hashb93551dc. No wider
foundations behavior is included. Source/corpus freeze released after terminal
success. Refresh main through green PR795 (unary operators) and PR796 (alloc/vec), fix
the E-P026 embedded implicit-receiver example, and finish pruning the old log
tail under the one-month rule. No other worktree or peer log is changed.

Own the fresh full compiler/default/bitpack/corpus/GDB/Clippy/UI/JSON gate on
this exact main-based extraction and approved same-repository corpus worktree.
Use serial host tests with normal guarded memory limits. Preserve every test;
no commit/push/merge until full acceptance and reviewed green PR CI. Sections
3–5 remain unfinished and out of this merge; all-five goal remains active.

### 2026-11-29 — Codex — measured gate throttle; synchronize green main

Full guard1528497 timed out/15 at the existing signed-shift integration case;
it is NOT accepted. It passed519 frontend, both23-case DWARF suites and the
four original debugger smokes first, but did not finish default Cargo or reach
bitpack Cargo/corpora. Source9ab82d73 remained identical. Normal-limit repro
1741125 measured39,744 memory-high events and60.83% pressure stalls at1.5GiB,
zero OOM events; stopped it intentionally, not a pass. No tests were disabled.

Exact unchanged case1746014 PASSED exited/success/0 in281.07s under explicit
6GiB hard/5GiB soft guard, peak4,777,418,752 and zero memory-pressure stalls.
Main's independent GitHub run46178085806 also passed this case in both modes.
The timeout was a resource-throttled gate, not proof of a diagnostic regression.
Keep default guard limits unchanged; use this measured bounded override for
fresh full acceptance. Host has23GiB RAM/19GiB available, one heavy job only.

Own latest main PR797 integration (generate-scope signals, both CI jobs green)
into this isolated tree, retaining its compiler hoist and all diagnostic-only
hunks. Then run every complete Rust/corpus/backend/diagnostic/artifact gate,
all listed real DWARF cases in both Cargo suites, original GDB smokes and actual
JSON/native/VCD execution. Only remove duplicate up-front execution of the
same DWARF suites; do not skip a case. Both fingerprints and libfst pin must
match. No new commit/push/merge; full foundations goal still active and sections
3–5 excluded. Normal compiler/corpus/peer worktrees stay untouched.

### 2026-11-29 — Codex — remove unfinished-feature claims from explanations

Read-only review found three copied explanation pages had later long-branch
additions tied to unmerged sections3–5: E-P003 applied-layout/trait-binding
checks, E-P007 shared integer-metadata evaluation and E-P036 registered Boolean
literal enforcement. Main still has the older paths; do not document those
future contracts as implemented or import their compiler changes into this
slice. Restore only these three pages to their original completed-diagnostics
content from ece29b70. Keep current-main E-P022 reserved/retired explanation,
newer shipped codes and the implicit-receiver E-P026 correction unchanged.

Stopped own full1753603 deliberately before editing embedded pages. Its dead/
success0 is cancellation, NOT a complete gate. It passed519 frontend,575
default library,23 default DWARF and the four original GDB smokes, but did not
complete both Cargo suites/corpora. Source954cb82c proof applies only to that
earlier candidate. A fresh full gate must rebuild the corrected explanations
and execute ALL original acceptance checks under the measured6GiB/5GiB guard.
Other explanations were compared with the original diagnostics checkpoint;
only the three unmerged-behavior additions are removed, no compiler semantics.

### 2026-11-29 — Codex — complete diagnostic integration accepted locally

Full guard1818272 completed exited/success/0 and independent audit10949 finished
0. Exact source11e400bf73c1608f2a44b07749533fcc7e60e9565fbe58db6d6ac53cf8893b10
and approved corpusb93551dca0f0b463f019f1ef6b43049b14daabb6db59de08cc8a9df33c5f5496
match before/after; libfst pin and clean submodule verified. Both COMPLETE Cargo
suites passed575/554 libraries, ALL277 expected integration targets and ALL23
listed real DWARF cases per mode. Also519 frontend,24 runner tests, twelve
specified artifacts, strict frontend/all-target Clippy, four original GDB
smokes, both247-program corpora and both64 UI/64 JSON matrices with56/56 codes
and two actual apply/recompile migrations. All58 explanations checked offline;
both JSON-mode native artifacts executed and produced valid VCD headers.

Float conformance needed more memory than the initial5GiB soft budget: measured
RSS5,287,216KiB and96,951 memory-high events, zero OOM/max events. Host had15GiB
available. Raised ONLY retained1818272 at runtime to8GiB hard/7GiB soft; same
bounded service, no restart, no source/test changes and no normal-default
changes. Float conformance passed in both corpora. Final peak5,787,635,712.
Record actual final caps, not the older6GiB/5GiB launch configuration.

Release the source/corpus freeze after terminal acceptance. Own acceptance-only
proposal/log prose, then commit ONLY this diagnostics slice and approved UI
fixtures. Code-only hash3c303aad86dec77ff009c2445fe1ec871816941b7d6149fab5cf738112f8ead7
includes embedded explanation pages and excludes only this log/proposal status;
it must stay identical after prose updates. Newer main9e1b1794 and corpusc6d96d4
were rechecked unchanged. Push/PR workflow now permitted by the user's merge
request and green-local condition. Additive corpus PR must land before compiler
CI needs its fixtures; corpus has no standalone workflow, do not invent checks.
Compiler PR still requires green CI before merge. All-five goal remains active;
sections3–5 and unvalidated long-branch features remain OUTSIDE this merge.

### 2026-11-29 — Codex — refresh diagnostic PR against newer green scope changes

Compiler PR798/head049ba44a now has BOTH CI jobs SUCCESS, run46261061411.
Inspected actual logs:575/554 libraries,23 real DWARF cases per mode,four GDB
smokes,both247 corpora and64 UI/JSON matrices with56 codes/two applied fixes.
Corpus PR47 is merged0398ee4 and its tree matches the validatedc166c3d fixture
commit. Compiler has not merged: main advanced after this run to d53f6471 via
green PR799 (private scopes) and PR800 (generate-scope records). The old CI
proves the9e1b1794 combination, not this newer merged tree.

Own integrating ONLY these already-merged main changes into the isolated
diagnostics branch, using a no-commit merge until current-main gates are green.
Preserve upstream removal of pub let/is_pub and the newer scope-record passes;
retain diagnostic suggestion producers,all58 accurate explanation pages and
default human/API behavior. Do not pull any unfinished foundations work.
Revalidate the actual combined tree,including new upstream scope tests and BOTH
complete Cargo/corpus/UI/JSON/debugger matrices. Explicit measured8GiB/7GiB
guard; no source/assertion waivers. Then normal integration commit with an
estimate/session trailers and fresh PR CI before final merge. No force-push or
admin bypass. Shared normal checkouts and broader prototypes stay untouched.

### 2026-11-29 — Codex — refreshed scope integration accepted locally

Combined full2401299 completed exited/success/0,peak6,545,674,240 under8GiB/7GiB,
normal two host test threads,no OOM/high events. Independent audit99352 finished
0. Sourcefc6d964e6e82ad9a28a8a5f4d5077f27013770df69139ee59f0350c31a0a719c and
corpusb93551dca0f0b463f019f1ef6b43049b14daabb6db59de08cc8a9df33c5f5496 matched
before/after. All519 frontend,575/554 libraries,ALL277 integration targets and
ALL23 real DWARF cases per mode,four original GDB smokes,strict Clippy,24 runner
tests,twelve artifacts,both247 corpora,both64 UI/64 JSON matrices56 codes/two
applied fixes,all58 offline explanations and executed JSON-native/VCD artifacts
pass. New private/generate-scope tests included in complete Cargo runs. Pin and
source-boundary checks compare with d53f6471 and include staged merge changes.

Release freeze after terminal audit; complete pending ordinary d53 merge with
estimate/trailers. Compiled-input hasha1d75d8f1c55733b3e0840614f16d82300fc53167ec932607a4b7c68b54252ea
includes embedded explanations and excludes only this log/noncompiled proposal
prose. Main also advanced to1a3d7ba6 solely by docs/proposals/rust-core-std.md
(PR791). Bring that documentation in normally after preserving its authors and
checking no compiled inputs change; do not redo code validation just for prose.
No inclusion reference to that proposal exists in src/scripts/tests/Cargo.
Then fast-forward push SAME PR798 and require new combined CI,not old049 CI.
No force-push/admin bypass; no unfinished foundations work. All-five goal stays
active,with only completed sections1–2 authorized for this first merge.

### 2026-12-04 — Codex — own qualified attribute syntax migration

User explicitly requests replacing apostrophe attribute access with :: while
leaving ranges and slice syntax unchanged. Work on isolated branch
feat/qualified-attributes at upstream main79e586f0. Own parser/lexer/resolver,
attribute consumers/printers,std/core,embedded tests and canonical docs needed
for this syntax change. Preserve character literals,namespace/enum/static
access,instance fields/methods,source spans and diagnostic behavior. Migrate
the actual sibling corpus without sweeping in its existing untracked fixtures.
No unfinished foundations changes included. Normal main/peer worktrees stay
untouched apart from the shared coordination notice. Full guarded Cargo,
actual-corpus and direct native gates required before a source commit; no push
or merge without separate authority.

### 2026-12-04 — Codex — preserve applied Self attributes during syntax migration

Initial migrated no-default-feature library matrix passes519tests in guarded
unit1275665(success/0). This is not full/native acceptance. Own the direct
self_paths interaction in syntax/methods.rs: leave non-call Self qualified
reads for resolution to classify,then normalize only namespace members.
Otherwise Self::high/low would lose the instantiated format used by From and
fixed-point bodies. Existing static calls/constructors and pattern rewriting
must keep their behavior. Add explicit namespace/attribute/span/legacy-error
regressions before proceeding to native/corpus validation.

### 2026-11-29 — Codex — include documentation-only main update

Completed tested d53 integration as f827fde7,then normal no-commit merge of main
1a3d7ba6. Its only incoming path is docs/proposals/rust-core-std.md (130-line
survey,already main PR791),read/reviewed as noncompiled proposal prose. No
src/scripts/tests/Cargo inclusion reference exists and compiled-input hash
a1d75d8f1c55733b3e0840614f16d82300fc53167ec932607a4b7c68b54252ea stays identical.
Preserve upstream author/history via an ordinary merge,not a manual copy or
rewrite of pushed049. Commit this prose-only integration with estimate/trailers,
then one fast-forward push and fresh PR798 CI. Source feature delta against main
must remain diagnostics-only. All-five goal remains active; nothing from the
unfinished constant/registry/hook branch is included.

### 2026-12-04 — Codex — qualified-access pipeline compatibility checks

Own syntax/imports.rs, syntax/sum.rs and existing mutable walker interactions
for this syntax migration. Receiver qualification must survive import expansion;
sum constructors must still lower Self::Empty before resolution, without eagerly
rewriting applied Self shape attributes. Preserve all prior sum validation.
First native QualifiedAttributes simulation passes; the initial full matrix
found the Self payload-variant regression and is not an acceptance result.
Add regression coverage for bounds/targets/payloads and primitive clock edges,
then rerun all guards on the final source before any source commit.

### 2026-12-05 — Codex — isolate corpus acceptance from unfinished foundations

Qualified-attribute smoke now passes native execution,VCD validation and the
E-P041 JSON edit/recompile check. The normal corpus checkout is based on38f4e01,
not matching origin/mainfc2bba8,and its seven UI failures reproduce on pristine
compiler79e586f0 (including unchecked layout-constant division overflow and
unfinished trait/Into diagnostics). No waiver or unrelated source fix included.
Following the owner's earlier separate-corpus-worktree approval,create another
worktree of the SAME sibling repository at origin/main for this isolated main-
based feature. Migrate its syntax and add only this feature's completed fixtures.
Preserve normal corpus WIP and peer untracked files; record its failures
separately. Final acceptance must use complete fresh guarded default/bitpack
Cargo,corpus,UI/JSON,native and lint checks before any source commit.

### 2026-12-05 — Codex — finish token consumers and recursive-parser safety

Matching-main corpus initially passed247/248; its sole failure exposed the
macro argument-count token consumer,now migrated to $xs::length. Legacy
$xs'length emits E-P041 with the same exact machine edit as ordinary reads.
Both old-accessor UI/JSON cases apply and recompile;67cases cover58codes.
The next full Cargo run exposed recursive-macro test stack overflow. Move
migration diagnostic construction out of recursive parser/expander frames into
one cold non-inlined reporter;all18macro tests then pass unchanged,no recursion-
limit or stack-size increase. Preserve the existing failing-foundations boundary.

Frozen compiled-input hash75044519c4c212c8389fd052a37dede7b27accf749fa1f2913bd4feb6dbffb14.
Complete acceptance job1577312 (full unit/log paths in local siox-jobs cache)
is running with12GiB/11GiB,swap0,core0:the previous float conformance run
measured8,788,492,288bytes and passed without OOM. Current front523,macro18,
strict all-target/all-feature Clippy,native/VCD and67UI/67JSON checks pass.
Default/bitpack full Cargo and248-program corpora must still finish before
committing. No source or assertion waiver;no push/merge authorization inferred.

### 2026-12-05 — Codex — qualified-access migration accepted locally

Final guarded unit siox-job-3000-1796473586091687263-1577312.service completed
exited/success/0,peak9,183,633,408bytes under12GiB/11GiB,swap0/core0. Frozen
source75044519c4c212c8389fd052a37dede7b27accf749fa1f2913bd4feb6dbffb14 and
matching-main corpus30a360b0803e11828dc6e514739198d192f889d987bb078eb020961de019de48
match before/after. Cargo.toml,Cargo.lock,build.rs and submodule pin unchanged.
All523 frontend,579/558 default/bitpack library tests,ALL314 integration targets
per mode,ALL23 DWARF tests per mode,both248 corpora,both67UI/67JSON matrices
(58codes/four applied fixes),strict all-target/all-feature Clippy,fmt,24runner
tests and explicit native/VCD smoke pass. Recursive-macro assertions and limits
unchanged. Guarded-run driver independently passes literal args,status,shared
serialization and deliberate isolated64MiB OOM without killing its parent.
AST-only graph update succeeds (7920nodes);no API or graph files added to Git.

Commit only this tested feature and its matching-main corpus/docs branches with
estimates and session trailers. Normal unfinished-foundations fixtures remain
separate;their baseline failures are not waived or swept into these commits.
No push or merge. Compiler and corpus syntax commits need coordinated landing
when published;the broader foundations goal is still unfinished.

Final paper audit also migrated the Typst chapters,appendix and bundled syntax
highlighter/theme;README no longer claims tick access. Guarded Typst0.15.1 build
1682829 finishes exited/success/0,peak103,034,880bytes;theme XML validates and the
rebuilt PDF is included with explicit binary Git attributes. These documentation
changes do not alter the accepted compiler/corpus hashes. No wiki publication.

Companion commits: siox-tests e9d6d119025e7e91d2f791641e8771d9e6a58c7d on
feat/qualified-attributes-main; siox-paper72ea3bc48adda053c7884e0950764fbca9c67aea
on feat/qualified-attributes. Normal corpus is restored to its original
integrate/foundations-main-20261105 branch at38f4e01 with all peer untracked
files preserved. Verified all46tracked differences were exactly this migration,
saved them as cache/tmp/qualified-attributes-foundations-corpus-migration.patch,
then reversed only those edits and our six accessor substitutions in two peer
untracked programs. Removed only duplicate owned fixtures already committed on
the tested branch. The saved patch applies cleanly for the later foundations
port;no peer data or work was reset. No unfinished-foundations source included.

### 2026-12-06 — Codex — finish the Siox source spelling audit

Updating remaining attribute spellings in std comments and matching-main
corpus comments/assertion messages on the isolated feature branches. Keep
deliberately invalid migration tests and shared foundations checkouts intact.

### 2026-12-09 — Codex — pair compiler CI with the migrated corpus

PR #873 passed the frontend and default backend on GitHub but failed when
its GDB step compiled the old corpus. Pin its corpus checkout to the tested
revision from siox-tests #49. Leave the shared main and foundations trees alone.

### 2026-12-16 — Claude — parallel LLVM optimization and code generation

Owning `src/llvm/aot.rs` plus a new `src/llvm/split.rs`, with small hooks in
`src/compiler.rs`, `src/driver.rs` and `src/driver/build.rs`, on branch
`feat/parallel-codegen`. Profiling all 238 corpus tests (release build) put
LLVM optimization at 42% and code generation at 32% of compile time, with
everything before LLVM at about 10%, so only the backend is parallelized:
function partitions are optimized and compiled on worker threads, rustc
`-C codegen-units` style. Frontend/IR lowering stays serial (not worth it).
No language, std or IR-lowering changes.

Result: splitting *before* optimization was rejected after measuring it: it
must export the design's internal state globals, and a stimulus process then
optimized to 63k instead of 5.7k instructions (11×). The landed split runs
after whole-module optimization and parallelizes code generation only, for
native test executables; single objects and `-g` stay serial. Corpus (238
tests, release, 16 threads): 37.8 s → 33.0 s, 21% on programs over 0.5 s,
identical VCD/stdout; peak RSS per compile up to 2.5× (177 → 430 MB).
Full `scripts/ci-local.sh` with Rust 1.90 under guard: all steps pass.
Separate finding, not in this change: the giant stimulus functions come from
`packed_meta_unknown` (llvm/process/slices.rs) and
`process_meta_operand_unknown` (state.rs) unrolling element × unknown
compares, and from statically false branches still emitted (float_sqrt).
### 2026-12-16 — Claude — fold constant conditions in merged hardware ifs

Working in `src/ir/lower/calls.rs` (`inline_merged_if`) on
`fix/fold-constant-merged-if`. An `if` without a `return` in an inlined
operator body lowered both arms and selected between them even when its
condition was a compile-time constant. `signed`'s `>>` has eleven
`if self::length > k` doublings, so every shift built 4103-element vectors.
In test builds that is unrolled per element: one `signed<8>` `a >> b` made
116k LLVM instructions, and `tests/operator_literals.rs`'s `signed<65>` case
compiled in 42 s / 4.5 GB.

### 2026-12-16 — Claude — whole-plane metavalue companions for wide vectors

Same branch, `src/ir/lower/metavalue.rs` (`logical_meta`) and
`src/ir/lower/source_values/` (new `planes.rs`, `unknown_elements`). From 32
elements, a logic operator's companion and arithmetic's unknown test work on
the four discriminant bit planes at once, std's truth tables turned into
sums of products, instead of tens of nodes per element. The `signed<65>`
shift test now compiles in 8.9 s / 183 MB in release (27.6 s / 617 MB with
the constant-if fold alone).

### 2026-12-16 — Claude — process constant ifs, debug logic copies, plane widths

Same branch. Touching `src/ir/lower/source_processes.rs` (`lower_if`,
`lower_statements`), `src/ir/lower/source_values/planes.rs`,
`src/llvm/process/debug/logic.rs` (`copy_logic_fields`) and
`src/llvm/process/slices.rs` (`packed_meta_unknown`).
`float_sqrt_test`'s testbench held 769k LLVM instructions. Process `if`s on
constants lowered both branches, and `float`'s `sqrt` keeps a 256-bit and a
128-bit root behind format conditions that never hold for binary32. Process
`lower_if` now builds only the branch a constant takes. A plain-arithmetic
integer `let` that nothing after it may write is recorded as a constant
that only `if` conditions read, so `if f + f + 6 > 62` folds too. Debug builds copied each inspected logic value
into its debugger buffer element by element at every statement: one
function per layout now. The "any unknown element" test in the backend
checks whole words from four elements up, and bit planes keep one width so
the LLVM value cache stops re-emitting them. `float_sqrt_test`: 2.99 s →
2.0 s release, 72 s → 4.1 s with `-g`.

### 2026-12-17 — Claude — value width reuse and debug select hoisting

Same branch. Touching `src/llvm/process/value_types.rs` (`process_value_at`,
new `exact_width`), `src/llvm/process/binary.rs` (operand widths, constant
shifts), `src/llvm/process/state.rs` (`process_meta_operand_unknown`) and
`src/llvm/process/debug/inline_values.rs` (`selected_value`). An unrolled
loop's state was read one bit wider by every later step, and every new width
rebuilt its whole tree: quadratic in the steps. A value is now reused at
another width when an exact-width bound shows the bits are the same; signed
`+ - *` no longer ask for an extra operand bit they never read; constant
shifts skip the range check; `==`'s unknown test uses the whole-word form;
a debug select builds an arm both arms read once, before the branch (it
doubled per link: 2047 joins in `pow2`). `math_sqrt_test` 1.87 s → 0.21 s
release, 3.9 s → 0.69 s with `-g`; corpus 2.5M → about 1M instructions.

### 2026-12-17 — Claude — test executables without the object ABI

Same branch. Touching `src/llvm/emit.rs` (`build_test_module`, unused
internal functions removed), `src/llvm/aot.rs` (`emit_test_object`),
`src/driver/build.rs`, `src/ir/functions.rs` (`nominal_id_key`),
`src/ir/lower/source_processes.rs` (`LoweringContext`), `calls.rs`,
`values.rs` and `src/llvm/process/debug/logic.rs`. A `--test` executable no
longer holds `sx_settle`, `sx_comb_*`, `sx_set`, `sx_read`, `sx_set_word` or
`sx_reset`, which its runtime never calls; plain objects keep them all.
Nominal keys, sized newtype bases and array families are looked up in maps
instead of scanning every definition. A function result under 64 bits is
sliced to its width, not `and`ed: `'Z'`, `'W'`, `'-'`, `'H'` and `'L'` were
lost on return. `not` over 64 bits uses a whole-word mask. `-g` logic
copiers are keyed by shape, not declaring span.

### 2026-12-17 — Claude — bitwise expressions as one table

Same branch. New `src/ir/logic_planes.rs`, used by both engines through
`src/ir/lower/source_values/planes.rs` and the new
`src/llvm/process/planes.rs`; touching `metavalue.rs`, `metadata.rs`,
`reconstruct.rs`, `passes.rs` and `src/llvm/process/{logic,slices,state,
value_types}.rs`. A bitwise operator rebuilt every element's 4-bit code and
looked it up in std's 81-cell table, once per operator. A whole bitwise
expression over at most two values is now one table, worked out from std's
own tables, and only the codes it tells apart are built; past two values a
part of it becomes an input. No operator is named, so a user's operator costs
what std's does. Machine instructions at 8 and 256 bits: hardware `not` 210 →
32 and 6,902 → 499; testbench `xor` 5,905 → 48 and 217,393 → 793.

### 2026-12-17 — Claude — functions of constants, operators in operator bodies

Same branch. Touching `src/ir/functions.rs` (`runs_on_integers`),
`lower_helpers/builders.rs` (`eval_const_exact`), `lower/calls.rs`,
`expressions.rs`, `operators.rs`, `collect.rs`, `values.rs`,
`source_operators.rs`, `source_array_ops.rs` and `source_processes.rs`. The
by-name lowering of `xor`, `nand`, `nor` and `xnor` is gone. It hid two bugs,
both fixed: a call with only constant arguments ran on plain integers, so
`x or 1` of an `unsigned<8>` 4 was 1 in both engines, and a custom operator
inside another operator's body had no hardware form (E-P017). Still open: a
hardware initial value that calls such a function (`let d: unsigned<8> =
f(4)`) folds on plain integers, as there is no evaluator for lowered values.
`and` and `or` are right there now, a result that wraps is not, and `not` of
a vector, which silently gave 0, is refused (E-P021) unless its operand is 0
or 1.

### 2026-12-17 — Claude — packed storage, steps 1 and 2 (feat/packed-storage)

On top of `fix/fold-constant-merged-if`. Owner's request: elements stored in
1, 2, 4, 8… bit fields packed into whole registers, mapped back to enum
values only on readout; plan in `docs/proposals/packed-storage.md`. Touching
`src/ir/lower.rs`, `lower/collect.rs`, `lower/metavalue.rs`, the conversions
in `lower/calls.rs` and `lower/source_processes.rs`, `src/ir/design.rs` and
the companion readers in `src/llvm/process`. Step 1 adds `src/ir/storage.rs`,
the one place that says how wide a field is and which code a variant has.
Step 2 gives logic enums codes of the compiler's own choice: the two binary
values are 0 and 1 and every unknown one has the top bit.

Done and green. The codes come from a type's own `impl LogicEncoding`, so no
type is named. Two things to know: `Design::enum_syms` is keyed by stored
code, with `Design::enum_number`/`enum_code` for the source's number; and a
growable array of a character enum now holds those codes too (it held
positions among the symbols, which a `for` loop read as values).
A hardware literal now spells its own vector's elements: the type checker
records them (`Typed::literal_elements`) and `bit_string_words` reads them,
where every string was decoded as std's `ULogic`. A clocked partial write still
loses the unknowns it writes over (on main too); see step 4 of the proposal.

### 2026-12-17 — Claude — packed storage, step 3, first part (feat/packed-storage)

Elements of one packed signal now have writers, an order, held values and
events of their own, as elements that are separate signals do. Touching
`src/ir/design.rs` (`part` on `Driver` and `NextUpdate`: the bits a write
covers, empty for all), `src/ir/lower/` (`body.rs`, `control.rs`, `writes.rs`,
`source_places.rs`, `values.rs`, `resolution.rs`, `diagnostics.rs`,
`source_values.rs`), `src/elab.rs` (an element of a vector family has the
element's type in a port connection), and two new passes,
`element_writers.rs` and `element_order.rs`. No layout changes yet: arrays of
`Bool`, `Bit` and enums still have a signal per element, and take the packed
form next.

Three behaviours change for existing vectors. One over an unresolved element
(`struct W([Bool])`) keeps the elements a path does not write, where it reset
them to the initial value. Two processes may clock separate elements of one
vector (`v[3..0]` and `v[7..4]`), which was E-P014; `[Logic; 8]` always allowed
it. And the W-P010 loop warning no longer fires on a carry chain through the
elements of an `unsigned`. E-P014 names the element both write (`E.v[4]`).

Found on the way, on main too and fixed in the next entry: a clocked slice
write, `v[3..0] = a;`, stores `'0'` for an `'X'` in `a`.

### 2026-12-17 — Claude — unknowns in partial writes (feat/packed-storage)

A write of part of a vector lost the unknowns of its source, and of the
elements it left alone, when they came from a signal that had no `$meta`
companion yet at that point: 10 of 16 forms, continuous and clocked, such as
`y[3..0] = a;` with `a` an input. The companion of a partial write was built
while lowering it. It is now derived in `propagate_metavalues`, from
`slice_merges` and the new `dynamic_merges`, when every companion is known.
`discover_companions` also runs before drivers are resolved.

So `Driver::meta` and `NextUpdate::meta` are gone. A value that has unknowns of
its own carries them itself: `with_metavalues(value, meta)`.

### 2026-12-17 — Claude — arrays of one-bit elements in one register (feat/packed-storage)

`[Bit; N]`, `[Bool; N]` and arrays of any two-valued enum are one packed signal
now, not a signal per element. `SourceLayout::array` decides it; such a layout
is `LayoutKind::Packed` with an empty `family`. Code that matches
`LayoutKind::Array` no longer sees them, and `array_of` does not either where it
means separate signals: use `separate_elements`. To take one apart per element,
as constants and the debugger do, there is `SourceLayout::spread`.

Two older bugs of packed vectors went with it:
- A slice against the declared direction (`y[7..4] = a[0..3]` on a `W<8>`) read
  and wrote its elements reversed. `packed_elements` and `slice_write` keep the
  written order.
- A process loop bounded by a port's range (`for k in a::low..a::high`) kept only
  its last write to a vector.

A port or constant with another range connects by position now, as an assignment
does; it used to match labels. Waveforms still show each element; the table
`sx_wave_signal_fields` says which bit of its signal one is.

### 2026-12-17 — Claude — every value enum stored by its count (feat/packed-storage)

An enum's signals, variables and elements hold an index by its count of variants,
whatever numbers the source gives them: `enum Two { A = 0, B = 200 }` takes one
bit and 200 is in a table. This is the owner's model, for value enums; one whose
variants carry data keeps its layout, with its tag such an enum.

`store_logic_codes` is `store_codes` and covers every enum, so
`Design::enum_numbers` can have an entry for any. Read a variant's number through
`enum_number`, and write one through `enum_code`; a `== 20` beside an enum too.

Enum numbers may be negative now (`Q = -5`), which #166 rejected because the
width came from the largest. `integer(Enum::Variant)` folds in the checker, the
elaborator and lowering, so it can size an array or an entity.

### 2026-12-17 — Claude — arrays of every value enum in one register (feat/packed-storage)

`WIDEST_PACKED_FIELD` is 64: `[Logic; N]`, `[State; N]` and the like are one
packed signal, each element in a field of 1, 2, 4, 8, ... bits. `width` of such
a `LayoutKind::Packed` is its bits, and `SourceLayout::length` its elements. Use
`ElementSpan` for which bits an element has. Its elements are whole codes
(`Lowering::code_elements`), so it has no companion, while a vector of the same
elements does: assigning one to the other converts.

New is `src/ir/element_loops.rs`, which turns element loops of hardware
processes into operations on words, in builds without debug information. Partial
writes now build on the write before them (`SourceValues::link`), and each value
and companion is computed once.

### 2026-12-18 — Claude — vectors with their codes grouped, step 4 (feat/grouped-vectors)

Working in `src/ir/storage.rs`, `src/ir/lower/**`, `src/ir/logic_planes/**`,
`src/llvm/process/**` and `runtime/**` (wip/group-hw, wip/group-tb, merged here).
A vector of a logic enum keeps one code per element, its bits grouped: the value
plane is bit 0 of every code, and the companion is the other bits, a group of N
for each. Where those bits are is in `storage.rs` (`companion_width`,
`companion_parts`, `group_parts`, `code_words`) and `LogicEncoding::packed`:
read and write a companion through them, never as 4 bits per element. The
runtime gets the layout from `sx_companion_*`; the process ABI is 17.

`GROUPED` switches the layout and is false until every test passes with it.
Hardware processes compile with `plain_planes`: their IR holds stored planes.

### 2026-12-18 — Claude — grouped vectors are the layout (feat/grouped-vectors)

`GROUPED` is true: every vector keeps its codes grouped, and the whole suite,
the corpus with and without bitpack, the UI, JSON and gdb scripts pass with it.
The 4-bit-per-element companion is no longer used; its paths stay behind the
switch until they are taken out. An operator on a vector takes the tables of its
element enum (`MetaTemps::element`, `Lowering::element_encoding`); std's default
logic type only where nothing names an element. A clocked update binds none of
its operands to a temporary signal, which it would read an edge late.

### 2026-12-18 — Claude — wide vectors read and written a word at a time, step 5 (wip/step5)

Step 5 of `docs/proposals/packed-storage.md`. A whole-value `and`, `not` or copy
of an `i1024` already becomes SIMD in LLVM, so it stays as it is. What changes is
an element at a run-time position: today it shifts the whole integer, 200
instructions to write one bit of 1,024. It is to read or change the one 64-bit
word that holds the element. Hardware reads a signal through `sx_read_word`, so
that word comes from the signal's memory. Touches `src/llvm/process/state.rs`
(`extract_dynamic_region`, `insert_dynamic_region`, `signal_value`),
`binary.rs`, `writes.rs` and `values.rs`; no change to the runtime ABI.

### 2026-12-18 — Claude — step 5: what the word paths are (wip/step5)

The word paths live in `src/llvm/process/words.rs`: `process_bits` (a slice of a
word or less of a wide value), `sparse_chain` (a bitwise chain that places an
element by `v << i`), `read_window`/`write_window` (used by
`extract_dynamic_aligned`/`insert_dynamic_aligned` in `state.rs`). Values up to
128 bits keep their shifts. `emit.rs` also changed: a wide signal's word in
`sx_read_word` and `sx_set_word` is a lane of its words, and the internal
`sx.process.read.part[.old]` reads a word of one part of a signal (a group of a
companion) so that LLVM loads that part alone: lanes of one load are copied
whole to the stack once two are read. Keep `%sx.state` packed and free of
variable offsets: GlobalOpt splits it into one global a signal only then, and
the grouped `not` of 1,024 elements went from 58 to 149 instructions without
that. `writes.rs` and `signal_value` did not change.

### 2026-12-18 — Claude — arrays of vectors and structs in one signal, step 6 (wip/step6)

Step 6 of `docs/proposals/packed-storage.md`. An array of vectors or structs is
to be one packed signal, as an array of enums is since step 3. Each element sits
in a field of 1, 2, 4, ... 64 bits or whole words. A vector element's field holds
its grouped codes, lowest group first, so `[unsigned<8>; 4]` whose elements can
hold unknowns has four 32-bit fields. A struct element has its fields side by side
in its field. It touches `SourceLayout::array` (`src/ir/layout.rs`), lowering of
element reads and writes (`src/ir/lower/**`), element writers and order, both
engines (`src/llvm/process/**`), waveforms and the debugger (`runtime/**`,
`src/llvm/debug*`). It overlaps step 5 (wip/step5) in
`src/llvm/process/{state,binary,writes,values}.rs`.

### 2026-12-18 — Claude — step 6: arrays of vectors done, structs next (wip/step6)

An array of vectors is one packed signal now (`PACKED_VECTORS`), each element in
a field of its value plane and grouped companion; arrays of structs still have a
signal per leaf (`PACKED_STRUCTS = false`) until the next commit. What else
changed with it: `PROCESS_ABI_VERSION` is 18 (wave field descriptors,
`sx_runtime_read_array_fields`); contested elements resolve per element and
leaf (`resolve_composite_contexts`, `resolve_planes` in `resolution.rs`); a
file read into such an array takes the elements' bits side by side
(`storage::file_segments`); the debugger's `$logic` views read codes out of the
fields (`debug/logic.rs`, `shows_logic`). Tests: `tests/packed_composites.rs`.
Note for anyone running the suite through `scripts/guarded-run.sh`: it does not
forward `RUST_MIN_STACK`; use `env RUST_MIN_STACK=8388608 cargo test ...` inside
the job, or `logic_vector_conversions` overflows the default 2 MB test stack.

### 2026-12-18 — Claude — step 6: arrays of structs in fields (wip/step6)

`PACKED_STRUCTS` is on: an array of structs is one packed signal, each element's
fields side by side in its field; a struct with a view or a field direction,
and a generate scope's record (`Entity#label`), keep a signal per leaf
(`storage::kept_apart`). Touches hardware lowering of field places after an
index (`composites.rs`, `writes.rs`, `source_bindings.rs`, `source_places.rs`
for procedures on an element, `calls.rs` for function locals,
`initializers.rs` for constant tables), the metavalue arena (a leaf read that
keeps no codes has no companion: `leaf_plain` in `source_values.rs`), and the
testbench engine (field places, `composite_part`; storage bindings to
separate signals, `stored_binding_leaf` in `bindings.rs` and `flags.rs`;
delayed writes into elements, `CompositeWrite` in `process/composites.rs`,
wired through `schedule_sites`, `emit_schedule_call` and
`emit_scheduled_apply`). A scheduled write without codes into a storage with
a companion now keeps the companion (`write_scheduled_place_masked`).
Correction to the entry above: `logic_vector_conversions` passes on the default
stack again since 71ad5ee3 (`host_call_value` out of line); do not raise
`RUST_MIN_STACK` for it.

### 2026-12-18 — Claude — remove the old storage layouts (wip/one-layout)

The grouped companion and packed arrays of vectors and structs are on for good,
so their switches go: `GROUPED`, `PACKED_VECTORS` and `PACKED_STRUCTS` in
`src/ir/storage.rs`, with every branch, helper and test that only the 4-bit
companion used. Touches `src/ir/{storage,logic_planes,passes,design}.rs`,
`src/ir/lower/{metavalue,resolution,writes}.rs`, `src/ir/lower/source_values/**`,
`src/llvm/process/{mod,values,logic,metadata}.rs` and `debug/inline_values.rs`,
`runtime/{process.h,wave.c}` (the companion layout the runtime reads; that
bumps `PROCESS_ABI_VERSION`), the tests that skip under the grouped layout,
and comments that still describe nibbles. I leave
`src/ir/lower/initializers.rs` and the testbench's constant-table seeding to
wip/const-tables. For that merge: `storage::code_words(codes)`,
`ExplicitMeta::of(codes)`, `stored_of(codes, ..)` and `code_element(codes, ..)`
lost the binary codes, encoding or value plane they no longer read, and
`GROUP_BITS` is gone (it was 1).

### 2026-12-18 — Claude — constant tables of structs and an index bound (wip/const-tables)

Three fixes on top of step 6. (1) A constant table of structs whose vector
fields hold metavalues is seeded with every leaf's codes, companion included,
through `src/ir/storage.rs` (`src/ir/lower/composites.rs`, where hardware seeds
a table; the testbench engine kept them already). (2) A table of structs with an
array field kept that array's codes, but nothing found them there, so hardware
read it clean: `storage::companion_spans` says where an element keeps codes, an
array's in a field among them. (3) A testbench index into an array by an
`integer<0..2>` variable that fails "index 2 is outside declared range 0..2".
Built on wip/one-layout (137c18e1), which removed `GROUPED` and
`PACKED_STRUCTS`.

### 2026-12-18 — Claude — three gaps of arrays in one signal (wip/composite-gaps)

Three fixes on top of wip/const-tables. (1) A testbench `[integer<0..3>; 2]`
that fails native codegen ("declares packed width Some(64), but its layout
requires 2"): testbench lowering in `src/ir/lower/source_processes.rs`. (2)
Hardware `TABLE[i].v`, a field of a constant table at a run-time index
(E-P017): `src/ir/lower/**`. (3) The debugger's `$logic` view and waveforms
of an array in a field of a struct element: `src/llvm/process/composites.rs`
and `debug/logic.rs`, through `storage::companion_spans`.

### 2026-12-18 — Claude — whole-array operator tables, whole-vector resolution, no `$metatmp` (wip/op-tables)

Three costs of the machine-code audit, on top of step 6 (461145e6). (1) An
operator on a packed array of a logic enum (`[Logic; N]`, nested arrays,
arrays of vectors) applies the element enum's table to every element at once,
on code bits interleaved at the field's stride, where it inlined std's scalar
operator per element: `src/ir/logic_planes.rs`,
`src/ir/lower/source_array_ops.rs`, `src/ir/lower/source_values/planes.rs`.
(2) Several drivers of a vector resolve through `Resolve`'s table over the
groups, not element by element: `src/ir/lower/resolution.rs`. (3) Combinational
companions keep their operands as shared arena values, as clocked updates do,
instead of `$metatmp` signals: `src/ir/lower/metavalue.rs`, `src/ir/passes.rs`.
I keep away from `src/llvm/process/{words,state}.rs` (wip/std-words) and
`src/ir/lower/{composites,initializers}.rs` (wip/composite-gaps).

Done (2026-12-19), four commits on wip/op-tables, not pushed: array tables
(b67b0152), resolution over the groups (e004e988), operand planes read in
the arena (06dac0d0), and comparison companions as arena values that
reconstruction takes up before the comparison (`reconstruction_order` in
`src/ir/lower/source_values/reconstruct.rs`). `$metatmp` in the 22 audited
programs: 260 -> 0, and none in the corpus. Still open: the testbench engine inlines array operators
per element (`inline_process_array_binary_operator`), and an array of vectors
with literal operands that are spread keeps the per-element path.
### 2026-12-18 — Claude — bit methods, element writes, wide shifts (wip/std-words)

Three patterns of the machine-code audit, on top of 461145e6. (1) std's
`count_ones`, `leading_zeros`, `trailing_zeros` (and the ones' counts) in
`std/bits.siox` as log-step algorithms instead of a loop per bit, same results
for metavalues. (2) A write of an element at a run-time position into a whole
signal: `src/llvm/process/{state,words,writes}.rs` and the staging code in
`src/llvm/emit.rs`. (3) Variable shifts of 65-192-bit values in
`src/llvm/process/**`, and maybe the widths of `std/float.siox`'s
intermediates. I keep out of `src/ir/lower/{metavalue,resolution,logic_planes}.rs`
(wip/op-tables) and composites/initializers (wip/composite-gaps).

### 2026-12-19 — Claude — outcome: element writes, float helpers, bit methods (wip/std-words)

Done on wip/std-words (not pushed). (1) An element written at a run-time
position into a signal of whole words (>128 bits, multiple of 64) is staged
as the value it was made from and then its changed words, through
`sx.process.stage.word.N` (`src/llvm/emit.rs`, `src/llvm/process/words.rs`):
`y = a; y[i] = v` at 1,024 elements 255 -> 118 instructions (a copy is 72).
(2) `std/float.siox`: `low_bits` as a remainder and the sign flips of `-` and
`neg` as a choice keep the hardware intermediates near 64 bits (binary32 `-`
2090 -> 936, `*` 1657 -> 1236). Variable shifts of 65-209 bits are no dearer
than a word-wise form in LLVM 23, so the compiler keeps them. (3) The bit
methods are not changed: std can tell `'1'` from `'H'` and `'U'` only by
comparing each element, and the compiler merges such a loop into word
operations (`src/ir/element_loops.rs`) only when it writes a signal, where a
mask of the `'1'`s costs 13 instructions at 64 bits. A log-step count over a
local mask costs what the loop does. Left for whoever takes it: merging element
loops whose result feeds an expression, and one masked write of the grouped
companion for an element write of a signal up to two words (40 instructions
over a copy at 8 elements, IR lowering).
### 2026-12-18 — Claude — copies between frames, more table reads (wip/composite-gaps)

Two more on wip/composite-gaps. (1) A whole array copied between a storage and
a local whose element frames differ (`let v: [integer<0..3>; 2] = u` gave 11
and 0) converts element by element, in both directions: Process IR lowering
in `src/ir/lower/source_processes.rs` and `src/llvm/process/**`. (2) Hardware
`TABLE[1].arr[1]` and a whole `TABLE[i]` (E-P017): `src/ir/lower/**`.

### 2026-12-18 — Claude — four open gaps and table reads as lookups (wip/composite-gaps)

Five more on wip/composite-gaps, one commit each. (1) Hardware `o = s[k]` of
an array of ranged integers into `integer<0..3>` (E-P003) and (3) `t.ps[j].a`
of a block local in a hardware process (E-P017): `src/ir/lower/**`. (2)
`v == [3, 2]` against an array literal: `src/ir/lower/source_processes.rs`
and `src/llvm/process/**`. (4) A signal of vectors seeded from a constant
with metavalues reads them clean: seeding in `src/ir/lower/initializers.rs`
and `composites.rs`. (5) A constant table at a run-time index lowered as a
select per entry, to be one lookup. Not touching operators over arrays,
resolution, `$metatmp`, std bit methods, element writes or wide shifts.

### 2026-12-19 — Claude — testbench array tables, masked element writes, spread literals (wip/op-tables)

Three more on wip/op-tables. (1) The testbench engine applies an array
operator through the element enum's table over all elements at once, from the
same `LogicEncoding` as hardware: `src/ir/lower/source_processes.rs` and the
array-operator helpers. (2) An element write at a run-time position on a
signal of up to two words becomes one masked write of the grouped companion,
where it wrote each plane apart: the write lowering in `src/ir/lower/**`. The
std-words agent's word-wise path for signals over 128 bits,
`src/llvm/process/words.rs`, stays as it is, and I do not touch
`src/llvm/process/{words,state}.rs`. (3) Arrays of vectors with a spread
literal operand (`masked`, `flipped`, `literal_meta`) take the table path
where that is general.
(4) The compile time of `logic_planes::cover` (`src/ir/logic_planes.rs`):
a cheaper minimization, the tables it gives the same or smaller.
(2, also) `src/llvm/process/binary.rs`: a shift by a run-time amount whose own
bits cannot reach the shifted width (a position zero-extended from an index)
shifts at that width with no range check. Nothing else in that file changes.

Done (2026-12-19), on wip/op-tables, not pushed: testbench array tables
(9a7b9c6d); run-time element writes as one masked write of the codes,
and shifts by a bounded run-time amount without a range check (f069daee);
IR-value bounds on the array tables (95f9a5a7); `cover` weighs prime
implicants only (2cb5eb6f, emitted LLVM unchanged over the corpus); and a
literal operand of an array of vectors stored with its codes for the table
(`src/ir/lower/source_array_ops.rs`). Found, not fixed: a testbench
`m and ["1111", "1XZ0"]` on `[unsigned<4>; 2]` fails to compile ("process
value is invalid"), already before this branch.

### 2026-12-19 — Claude — testbench literal operands, ranged integer initial values (wip/op-tables)

Two bugs on wip/op-tables. (1) A testbench `m and ["1111", "1XZ0"]` on
`[unsigned<4>; 2]` fails to compile ("process value is invalid"): the
root cause, for every operator and literal shape that takes that path. (2)
An `integer<2..5> in` port starts at 0 and fails its own range check at
time 0: the initial value of a ranged integer (port, signal, local, struct
field) in both engines and both layouts. The IR-arena agent rewrites the
arena constructors in `src/ir/lower/{source_values,source_processes}.rs` and
`canonical.rs`; my edits there stay minimal and are named here when made.

### 2026-12-19 — Claude — element loops into expressions, bit methods, unsigned sums (wip/std-words)

Next on wip/std-words: (1) the compile time of `leading_zeros`/`trailing_zeros`
at 64 bits (over 10 minutes), wherever it goes; (2) `src/ir/element_loops.rs`
merging element loops whose result feeds an expression, then std's
`count_ones`/`leading_zeros`/`trailing_zeros` log-step over that mask;
(3) hardware's `integer(m + m)` of an `unsigned<8>` not wrapping, and the two
engines' disagreement on arithmetic over metavalues, with differential tests.
Still away from `src/ir/lower/{metavalue,resolution,logic_planes}.rs` and
composites/constant tables where I can.
### 2026-12-19 — Claude — testbench code overhead (wip/tb-overhead)

The seven testbench findings of the machine-code audit, on top of 924e55b4,
one commit each. Shared files: `src/llvm/process/{instructions,writes,flags,
state,entry,functions,binary,words,values}.rs` and the debug info in
`src/llvm/process/debug*`; the runtime declarations' attributes (no change to
`runtime/*.c` planned); for statement-bodied functions
`src/ir/lower/{cfg_calls,source_processes}.rs`. (1) An assert's constant
message joined at compile time and its failure path cold; (2) `.old`
snapshots only for storages whose change something observes; (3) locals no
`await` crosses in allocas, runtime declarations with the attributes their C
allows; (4) statement-bodied functions shared when they neither read state nor
suspend; (5) calls with constant arguments inlined; (6) adjacent constant
print parts merged; (7) a run-time index into a local array at index width.
I keep away from the index and arith error latches in `state.rs`, the resume
switch in `entry.rs`, the signal read cache in `value_types.rs` and `emit.rs`
(wip/llvm-overhead), and from `inline_process_array_binary_operator`
(wip/op-tables).

### 2026-12-19 — Claude — testbench overhead: shared files beyond the plan (wip/tb-overhead)

- `runtime/process.c` and `runtime/process.h`: two new entry points,
  `sx_runtime_format_unsigned_word` and `sx_runtime_format_signed_word`, an
  integer of at most one word by value (the print item). Nothing else in the
  runtime changes.
- `src/llvm/aot.rs`: one unit test's design now reads its storage's
  `::event`, since only an observed storage keeps a snapshot and a changed
  flag.
### 2026-12-19 — Claude — process overhead that reaches machine code (wip/llvm-overhead)

Six costs of the LLVM audit of hardware processes, on top of 924e55b4, one
commit each. (1) The one-case resume switch and an unused `runtime.failed`
block: `src/llvm/process/entry.rs`. (2) Masks after slot loads: the slot
loads in `src/llvm/emit.rs` (`load`, both layouts) get the facts LLVM lost.
(3) One valid flag per staged group, a signal with its companions:
`process_staging` and the commit loop in `src/llvm/emit.rs`, the stage calls
in `src/llvm/process/**`. (4) Index and arithmetic latches as a cold branch,
and the runtime's per-activation failure check: `src/llvm/process/state.rs`,
`entry.rs`, `runtime/process.c` (with `PROCESS_ABI_VERSION` if the contract
changes). (5) Sensitivity of clocked processes from their event conditions:
`src/ir/lower/hardware.rs` (and an IR helper beside it), and `::event` in a
process read as a change. (6) The signal read cache handed down through
dominating blocks: `src/llvm/process/{value_types,state}.rs`. I keep out of
`src/ir/element_loops.rs`, `src/ir/lower/{composites,initializers}.rs` and
the testbench engine's array operators.

Scope added the same day: (7) a value holding a check is built once per
block whatever selections reach it, its checks latched once per statement
under the activity folded down the value graph: new
`src/llvm/process/checks.rs`, the cache lookups in `value_types.rs`, the
latch and narrowing sites in `values.rs`, `binary.rs`, `aggregate_logic.rs`,
and flushes in `entry.rs` and `functions.rs`. (8) `DominatedValues` keyed
cheaply. (9) Per-signal helpers in `src/llvm/emit.rs` built on first use, and
one wave symbol string per distinct symbol in `metadata.rs`. Also the casts
and dead loads the module audit found in what processes hand to LLVM
(`read_word_accessor` in `emit.rs`). Each `emit.rs` change is named in its
commit.

### 2026-12-19 — Claude — integration of the overhead branches (wip/integrate2)

`wip/integrate2` merges wip/ir-arena's base (wip/integrate plus
wip/composite-gaps), wip/op-tables, wip/std-words (b71ac9e0),
wip/tb-overhead (a720df6c) and wip/llvm-overhead (07993d43). The one code
conflict, `process_value_supported_in_layout` in
`src/llvm/process/support.rs`, keeps std-words' memo (`InLayout`) and moves
composite-gaps' frame check into `InLayout::answer`. With llvm-overhead's
failure exit made only where something branches to it, the testbench assert
bound counts that exit's `ret` (8 -> 9). The agents of those branches were
stopped by a usage limit with work uncommitted in their own worktrees.

### 2026-12-19 — Claude — testbench loops and locals (wip/integrate2)

For the `bit_methods_test` testbench regression after std's log-step bit
methods (825 -> 4,154 machine instructions):

- `src/llvm/process/activation_locals.rs`: after emission, without `-g`, a
  process local or `for` loop state whose global only plain loads and stores
  touch, and which no activation reads before writing, becomes an `alloca`
  of its process function; the reset's stores to it go. State an `await`
  crosses stays a global.
- `entry.rs`/`loops.rs`: a `Goto` into a loop header that has no
  instructions goes straight to the loop's start (entering) or next element
  (back edge), not through the header's test of its `active` flag; a header
  nothing reaches any more is deleted. A range loop with constant bounds
  steps one way instead of choosing per step. LLVM now counts and unrolls
  such loops.
- `source_processes.rs`: a function of integers called on constants is
  evaluated while lowering (`constant_call`), as width positions already
  are: `clog2(8)` in a testbench was a recursive call per activation. A
  debug build (`-g`) keeps such calls, so a debugger still stops in them.
- `std/bits.siox`: the step loops run `0..clog2(x::length)`, not `0..31`.

One `count_ones` on `unsigned<8>` in a testbench: 558 -> 200 instructions;
`bit_methods_test` 4,154 -> 2,337. Corpus (244 test programs, default
layout): testbench 61,084 -> 52,546 (-14%), hardware 36,504 -> 35,129.

### 2026-12-19 — Claude — the operator branch's two open bugs (wip/integrate2)

Taking over the two bugs wip/op-tables noted and left open (its agent is
stopped by a usage limit; the branch holds no fix for them):

- A testbench `m and ["1111", "1XZ0"]` on `[unsigned<4>; 2]` did not lower:
  the right literal kept the checker's `[[Char; 4]; 2]`. In
  `source_processes.rs` a string or array literal on the right of a vector
  or array takes the left's type, as a character literal already did. The
  same rule fixes `u == "1010"` on `unsigned<4>`, which compared characters
  and was false in a testbench (true in hardware). `narrow_to_type` leaves a
  text literal unresized, and `llvm/process/{values,support}.rs` emit a
  vector's text literal with metavalues (`"10X0"`) as an operand through its
  layout, which already read its codes.
- An `integer<2..5> in` port started at 0 and failed its own range check:
  `ir::range_start` is the start of a range without zero (its value nearest
  zero), used for signals, storage and locals without an initializer and for
  hardware defaults; the reset's staging of a bound port also latches the
  value the commit checks, which it checked as zero.

Tests: `tests/range_start.rs`, and one in `tests/operator_literals.rs`.

### 2026-12-19 — Claude — text literals under every bit operator (feat/enum-backend, #988)

Checker (`src/types/operators.rs`, `expressions.rs`): a literal that
coerces to an operator's owner is looked up as the owner, so `u and
"1100"`, `u or "1100"` and `u xor "1100"` are accepted as `u + "0001"` and
`u and 12` were; an array literal on the right of a custom operator is the
left's array (`m xor ["1100", "0011"]`, as `m and [...]`). Both engines
already lowered them once accepted. Test in `tests/operator_literals.rs`.

### 2026-12-20 — Claude — one pipeline, step 1: the reduction (feat/one-pipeline)

Starting `docs/proposals/one-pipeline.md` step 1 on `feat/one-pipeline`,
branched from `feat/enum-backend` (#988). Touches: `src/ir/reduce.rs`
(new), the end of `ir::lower::source_processes::lower` (calls it unless
`-g`), and `--test` with `--emit ir` / `--emit llvm-ir` (`driver.rs`,
`compiler.rs`, `llvm/emit.rs`) to see a testbench's IR. Hardware is not
changed.

What the pass does, per procedural process, by a forward dataflow over
its blocks: a local is read as the number or value last written to it
(never across an `await`, a call that may write it, or a write to what
the value reads); a loop over a constant range with no `await` is
unrolled (4,096 iterations a loop, 65,536 instructions a process);
decided branches and `match`es become jumps; writes nobody reads are
dropped; jumps chain. Index checks: a loop's variable lies in its range,
a branch bounds what it compares, and a check that passed holds until
what it checked changes, so later reads of that index go unchecked. A
ranged local's declared range is *not* trusted at a read: a write out of
it latches and the process goes on (`r: integer<0..7> = 8` then `x[r]`
still fails on the index).

Bugs the full suite found, fixed before commit, each with a test in
`tests/reduction.rs`: a `String`'s type length (0) was read as its length,
so std's `replace` looped until memory ran out (a length is now known only
for a literal or a nonzero array type); a struct or vector value was
forwarded into an operand's place the emitter cannot build it in ("direct
Process IR lowering is incomplete"), so only scalar locals forward now; and
an unrolled loop's copies shared an effectful call's value, which the
emitter built once, so a loop with an effect stays a loop.

Step 2 on the same branch (owner's direction, 2026-12-20: simulate as GHDL
and NVC do, and leave turning a design into a circuit to a later RTL
conversion): the unroller leaves the simulation pass, which keeps loops
for LLVM. It stays in the history of `afc9e644` for the RTL side. Over the
corpus, IR before LLVM's passes falls from 177,686 to 173,457 and grows in
no file; machine code falls from 87,678 to 87,192. LLVM does not unroll
std's bit loops: `count_ones` on an `unsigned<8>` is 191 machine
instructions, as before the pass (46 with the unroller).

Step 3: a write that takes a ranged local or testbench `let` out of its
range stops the process at the write (it latched and went on; a local's
declaration initializer was not checked at all), so the pass trusts a
ranged local's declared range at a read. Touches `llvm/process/writes.rs`
(`RANGE_STOP`), `state.rs` (`exit_on_latched_failure` checks it), `entry.rs`
(a ranged `Declare` is checked) and `Design::range_sites` (a ranged local's
writes are blamable sites; storage keeps site 0). Signals are unchanged.
siox-paper's language.md 3.26 says the same, on its branch
`docs/ranged-local-write-stops`. Tests: `tests/ranged_local_write.rs`.

### 2026-12-20 — Claude — one pipeline, proposal step 2: hardware as processes (feat/hw-processes)

Proposal step 2 (docs/proposals/one-pipeline.md), behind the unstable switch
`-Z hardware-processes` (`CompileRequest::with_hardware_processes`,
`ir::LowerOptions`). With it, every process and concurrent statement is
deferred as a procedural item and lowered by the testbench (CFG) lowering,
as an item with a non-unrollable loop already was. A generate that builds
instances stays structure. Off, nothing changes. Touches the lowering
(`lower/body.rs`, `resolution.rs`, `metavalue.rs`, `element_order.rs`,
`diagnostics.rs`, `source_processes.rs`) and process codegen
(`llvm/process/entry.rs`, `writes.rs`, `places.rs`, `logic.rs`,
`metadata.rs`, `debug.rs`).

What the CFG lowering learned: several processes driving one resolved signal
each write a hidden contribution signal (`path$driverN`, in
`ProceduralItem::contributions`), which an evaluator driver folds through
`Resolve` as it folds concurrent assignments; what a process leaves
unwritten of a resolved vector is the neutral value, written at the start of
each activation unless its first block writes the whole signal; an `inout`
port's name is the parent net it shares (`ProceduralItem::aliases`); a
procedural write of a signal with a companion stages its codes, an
aggregate's leaf by leaf; an element's `::event` and `::old` come from the
signal's old value; a function parameter is never an instance signal of the
same name; an integer foreign result or integer expression promoted to real
is worked out as the integer and then converted.

Corpus with the switch, against without, same build: 241 of 244 testbenches
give the same output and waveform; build time +4.7%, run time equal. Left:
a dynamic-index write into a row of a 2-D array signal
(`hardware_procedure_places_test`), a trait method on a view port
(`protocol_view_traits_test`), and `aggregate_operator_values_test`, which
does not build. Tests: `tests/hardware_processes.rs`.

### 2026-12-20 — Claude — step 2 follow-up: the last three, and two waveforms (feat/hw-processes)

Correction to the entry above: of the 241, two gave the same output but a
different waveform. With this follow-up, all 244 corpus testbenches give the
same output and the same waveform with `-Z hardware-processes`; build time
+4.8%, run time equal. What changed:

- An element-wise operator takes its operands apart at the value: a choice
  between arrays (`a and if c { b } else { [..] }`) by its arms, an array of
  arrays by its rows (`not matrix`), each row's elements through the
  operator again (`source_processes.rs`, `process_array_operator_values`).
- A write through a runtime index into an array whose rows are signals of
  their own (`put(matrix[i], ..)`) becomes one guarded write per row
  (`split_group_index_writes`).
- A method on a view port is its view's (`bus: Spi SpiController`):
  `view_method` looks the receiver's declared view up first.
- Both pipelines: a number or character signal gets no metavalue companion
  (`metavalue.rs`, `holds_no_metavalue`); default mode dumped an `integer`
  port driven from a Logic vector as all `x` (`signed_widen_test`). And the
  wave writer writes a one-bit signal with codes as a scalar change
  (`runtime/wave.c`), as one without codes.

Default mode still cannot build `matrix[index] = [..]` written directly in an
impl (E-P017, older builds too); the switch can.

### 2026-12-20 — Claude — step 2: value graphs and LLVM size (feat/hw-processes)

Measured the proposal's "value graphs no larger" over the corpus (IR values
and LLVM instructions before LLVM's passes, both modes, same build). Before
this entry the switch gave -1.2% values but +14.6% LLVM instructions. Two
causes, both fixed:

- A write through a runtime index into one packed signal (`word[i] = d`)
  became an `if` chain over every label (`dynamic_signal_write`, meant for
  arrays of signals): 128 branches for an `unsigned<128>`. It now keeps
  the label chain for two or more signals; one signal takes the dynamic
  place, whose signal write now stages its codes too (`llvm/process/writes.rs`).
- Every Logic signal a procedural item wrote got a metavalue companion.
  Lowering now gives one at once only where a driver reads the signal; the
  new `ir/companions.rs` decides the rest from the lowered processes: a
  process that reads a signal with codes (a companion, a scalar enum, an
  array kept whole that carries them) or makes a metavalue (a non-binary
  literal, a default, an uninitialized local, a call it does not look into)
  gives its written signals companions, to a fixpoint. Companions are
  appended; nothing is renumbered.

Now: 244 of 244 the same output and waveform; build time equal (17.95 s on,
18.08 s off); IR values -2.4%, LLVM instructions before passes +1.2%, larger
in 104 tests. What stays larger is mostly loops kept as loops (the step-1
direction: simulate as GHDL/NVC do; std's `count_ones` and friends, a
`for` filling an array) where the evaluator folds or rewrites them, and a
heavy generic word-insert for a runtime-indexed element write.

### 2026-12-20 — Claude — step 3: hardware as processes by default (feat/hw-default)

Touches lowering (`ir/lower/*`), process codegen (`llvm/process/*`) and
`llvm/emit.rs` (`sx_settle`). Branch from `feat/hw-processes`; nothing pushed.

The default is now processes; `-Z evaluator` / `with_hardware_processes(false)`
opts out. Gates: suite green, corpus 255/255 (bitpack too), UI 68/68, JSON,
gdb. Changes the flip needed: `sx_settle` runs ready processes after the
event blocks; generate leaves that write their own locals stay one item; a
clocked `if` with a constant condition lowers its taken branch only; driver
context numbers are never reused (an output connection's was the next
item's); contested composites split into contributions; signal-group
layouts; `View@Type` trait methods; edge-only method state holds; debug
frames read signal-group parameters; std `elements` by `value::high`.

Pinned to the evaluator, with notes: tests of its driver graph and
whole-word lowering, the debugger's demand-driven partial returns (process
code runs a function whole), and five size tests where processes are
still larger: bit counts (~720 LLVM instructions vs 32), an 8-bit element
write (107 beyond a copy vs 50), a 1,024-bit element write (masked whole
stage, not a word), a literal array operand (values grow with elements), a
field of a constant table (152 vs 100: the entry built whole twice).
Open for the owner: whether "value graphs no larger" must hold before the
flip lands; `integer(s)` of a signed vector (spec: raw bits; the evaluator
sign-extends, the processes follow the spec).

Follow-up, same branch: a constant table read at a run-time index is now a
lookup per field. A table of struct literals becomes a table per field
(`TABLE[i].v` reads the `v`s alone), a struct literal written to a struct
of signals is a write per field, a wide constant read at a run-time index
loads from a constant array (`sx.table.*`), and an element's stored value
is read once for its values and codes. Constant table reads: 20/38/11/17
LLVM instructions over 8 entries and 20/36/10/16 over 128, where they were
152 and more; the table-cost test runs as processes again. Next: the
element write's emission (zero bases, code decodes).

Follow-up 2, same branch: element writes and literal operands. A dynamic
insert into a zero base keeps nothing to clear; a code's bit that is one
bit of the code is that bit (else one mask test, for a narrow code); an
index whose unsigned width keeps it in range needs no wrap; companion
groups into a zero companion are joined. A write of bits in one word of a
wide unranged signal stages that word (`sx.process.stage.word.masked.N`),
codes too. Repeated constant elements of an array literal are one value.
The 8-bit element write is 39 beyond a copy (was 87, budget 50); the
literal operand's values no longer grow; the 1,024-bit write stages words.
value_emission and word_access are back as they were before step 3. Left:
bit counts (~715 instructions as loops, ~45% of it tracking codes of std
locals that only ever hold '0'/'1').

Follow-up 3, same branch: locals of known elements. After the reduction,
`ir::mark_known_locals` marks each local to which only values without codes
are ever written (numbers, arithmetic on them, a `'1'` into an element,
other such locals; a `for` over a vector, or a local handed to C or the
runtime, counts as unknown), and the emitter keeps no companion for it.
count_ones over 64 bits went from 715 to 297 instructions as processes, the
same at 8 bits; results match `-Z evaluator`, 'X'/'Z'/'H' inputs included.
What is left of the bit counts is std's loops, kept as loops (NVC); the
size test in bit_methods stays on the evaluator.

### 2026-12-21 — Claude — one pipeline, step 4: removing the evaluator

Branch `feat/evaluator-removal`, stacked on `feat/hw-default` (#1017), in the
`sioxc-g-tb` worktree. Touches lowering (`src/ir/lower*`), the scheduler
forms and process codegen. Stages: (1) the evaluator is no longer a
simulation path: `-Z evaluator` and `with_hardware_processes` go and its
pinned tests move to processes; (2) the lints and each item's writes come
from the item's CFG, so the evaluator no longer lowers items; (3) the
evaluator's item-lowering code goes, and the event-block paths nothing
feeds. Net resolution (contribution folds) and wiring stay as they are for
now.

Stage 1 notes (same day). Tests that read `design.drivers` or
`event_blocks` of an item now read its process; the driver interpreter in
`src/ir/tests/packed.rs` is an executed testbench in
`tests/packed_composites.rs`. Found on the way, and fixed here: `x::ascending`
was a run-time read of the signal (it folds like the other bounds now); a
constant expression was lowered again at every read (it folds where read);
the per-element "never driven" lint was off for every procedural item since
#1017. Settled by the spec rather than by the evaluator: `integer(s)` is the
raw bits, and a call runs whole, an unread field's effects included, so the
debugger tests' `abort()` fields are plain values now. Also here, though it
is main's: `LATCHES` in `src/llvm/process/state.rs` was one counter for the
whole process, so a design compiled beside another one got a spurious latch
check (a flaky instruction count in `packed_composites`); it counts by
thread now. `ProcessIr::reachable_values` is new and public: size tests count
the values in use, not the arena. Open: a concurrent `for` is a process per
element (`element_loops::one_operation_for_all_elements`, ignored with that
reason).

The debugger suite (`tests/debug_info.rs`) is ported with four emitter
fixes of its own: a packed type is named by its family's short name
(`Word[5]`); a struct-literal binding is shown field by field; a ranged
integer with a negative bound stored in under 64 bits is sign-extended
before it is converted (`integer<-8..7>` holding -3 was 13 in 5 bits, not
29). Not fixed, from that port: a hoisted effectful call's frame has no
source caller and unreadable arguments, a pure frame is entered once per
statement that reads its result, a ranged integer local keeps 64 bits, and
a statement over several lines gets one line-table row.

Found by that port, and fixed (it predates this branch, in the testbench
path too): a function expanded as a value ran a call bound by a `let` or
passed as an argument once per selected read of it, or never
(`let pair = partial(v); return if l { pair.left } else { 0 };`). A
function that binds a foreign call or a random draw and reads it only
under a selection is expanded as a CFG now (`selects_bound_call` in
`source_processes.rs`), so the call runs where it stands, once; the
debugger then shows the caller's local whole. The other three debugger
gaps above stand.

Stage 2 notes (2026-12-21). `ir::lower_in` is the one lowering entry: it
takes the typed program and the test plan and returns the design with the
result of the scheduler view; `ir::lower_processes` is gone, so call
`lower_in` (or `lower`, without tests) where you called both. The items
are lowered to processes right after the entities are walked, before the
lints and the resolution, in an arena `ProcessIr::append` renumbers behind
the wiring's. What an item writes and reads is found from its process
(`src/ir/item_facts.rs`, read by the lints through
`src/ir/lower/item_writes.rs`); `Lowering::deferred`, `with_deferred` and
`unrolled_partly` are gone. `ProcessTerminator::Match` has a new field,
`covered`: the arms name every value of the scrutinee's type, so the
fallback is no path a lint counts, though a metavalue still takes it.
`Typed::covers_tuple_match` is `covers_match` and answers for enums too.
The evaluator still walks each item, for its own errors only: its drivers
of an item are dropped where they are made. Diagnostics of all 326 corpus
and UI designs are the same, text and position. Changed, in probes only:
what a loop of a run-time bound writes is seen (it drew "never driven",
and no E-P014 beside a second writer), and a chain through a constant
loop's elements (`o[k] = o[k - 1]`) is no W-P010.

Stage 2 done (2026-12-21). The evaluator no longer walks a process or a
concurrent statement: `lower_impl_item` gives it a driver context and hands
it to the process lowering, and only a generate that builds instances still
goes through `lower_stmt`. If you add a check on what an entity's
statements say, it does not belong in `src/ir/lower/control.rs` any more.
Where the evaluator's checks went: a non-place assignment target, `after`
outside a testbench and a hardware `for` over an array are the checker's
(`src/types/assignments.rs`, `statements.rs`); a constant index or slice
bound outside its labels is the process lowering's (`index_outside` in
`source_processes.rs`, one wording with the checker's: "index N is outside
.." for an array, "bit N" for a vector); an index a loop makes constant,
assignment widths and recursion with no end (E-P015) are read from the
item's process (`src/ir/item_facts.rs`, reported in
`src/ir/lower/item_writes.rs`). `LoweringContext::loop_bounds` is
`notes` (`SourceNotes`), which also names the function of a recursive call
that keeps a frame.

Stage 3, first part (2026-12-21). A generate that builds instances is
elaborated like any other now: its statements are items of the process
lowering, its instances stay elaboration's. `ProceduralItem` has a new
field, `instances`: the name each instance of the generates around the
item is declared by and the one it was built under (`s`, `s_0`), written
into the item's statements before they are lowered
(`name_built_instances`), so a statement may read its own iteration's
instance. `Lowering::lower_stmt` is called from one place only, an
output port connected to a place (`connect_output_place`); do not add
callers, the rest of it is about to be deleted.

Stage 3 done (2026-12-21). The evaluator's statement lowering is deleted.
`src/ir/lower/control.rs` lowers one statement, the assignment an output
port connected to a place is (`connect_output_place`), and the match of a
value. Gone with it: block locals (`block_scopes`, `declare_block_local`,
every `block_local_*`), statement calls (`src/ir/lower/source_calls.rs`,
`lower_method_stmt`, `lower_free_stmt`, `lower_source_procedure`), the
event and combinational block lowering, tuple-target leaves, the coverage
helpers of the old latch lint, and `Hierarchy::covered_matches` with
`Typed::covered_matches` (ask `Typed::covers_match`).
`source_layout_family` is in `source_bindings.rs`. The expression lowering
and the inliner stay, for wiring and Resolve folds. If a branch of yours
changes one of the deleted functions, the change belongs in
`src/ir/lower/source_processes.rs`.
`lower_stmt` takes the assignment only now: its guard was `None` at every
call, and `dynamic_write`, `dynamic_aggregate_write`, `slice_write` and
`slice_write_base` lost their guard, `sequential` and `pending` parameters
with it. Open, for the owner: no design fills `Design::event_blocks` from
the lowering any more (`derive_scheduler_forms` projects none), so its
readers in `src/ir/query.rs` and `src/llvm/emit.rs` are the next cut, or
stay as the view the RTL conversion starts from.

### 2026-12-23 — Claude — merge main into the one-pipeline stack

Merging `origin/main` (f5b461e1) into `feat/packed-storage`, then upwards
through `feat/enum-backend`, `feat/one-pipeline`, `feat/hw-processes`,
`feat/hw-default` and `feat/evaluator-removal`; merge commits, local until the
owner approves a push. Owning all of `src/ir/lower*`, `src/ir/functions.rs`,
`src/types` and `src/llvm` in those worktrees meanwhile. How the two sides
meet: main's structure wins (selection by `DefId`, the shared constant
evaluator, `EnumValues`), and the stack's storage goes into it. An enum is
stored as its code (its position among the variants, a width by count), the
source's number is read from `EnumValues`; `constant_words` holds numbers and
`const_values` holds codes. `Design`'s exported tables keep their string keys.

Also from the merge: a constant function may leave a local at its default and
write a part of one (`let r: [Bit; 70]; r[0] = '1';`), as the stack's constants
do. Negative enum numbers stay legal, so `ui/enum_phase_values` in the corpus
needs its two E-P003 lines removed when this lands.

### 2026-12-24 — Claude — the stack is merged with main, locally

`feat/packed-storage`, `feat/enum-backend`, `feat/one-pipeline`,
`feat/hw-processes`, `feat/hw-default` and `feat/evaluator-removal` each hold
main at f5b461e1 through merge commits, with the full gate green at each.
Nothing is pushed: that waits for the owner. `src/ir/lower*`,
`src/ir/functions.rs`, `src/types` and `src/llvm` are free again on main.

### 2026-12-24 — Claude — held writes, a delta limit and shared port signals

Three branches on top of `feat/evaluator-removal`, local until the owner
approves a push: `fix/held-writes`, `fix/delta-limit`,
`feat/share-port-signals`. Owning `src/ir/lower/resolution.rs`, the end of
`src/ir/lower/source_processes.rs`, signal storage in `src/llvm/emit.rs` and
`runtime/process.c` meanwhile.

`fix/held-writes` repairs a regression of the stack against main: a process
alone on a vector released it to `Z` whenever its condition was false, where
main and VHDL hold it. It belongs in before `feat/hw-default` reaches main.
Now such a process drives every element it writes anywhere, and only the
elements it writes nowhere are `Z`, from the signal's initial value. An
element selected by a runtime index therefore holds when the index moves, as
in VHDL; main releases it.

`feat/share-port-signals` (`src/ir/ports.rs`): once the processes are complete,
a signal written only by a connection that copies another whole signal becomes
that signal, and the copy goes. `Design::connected` maps the name to the
signal that is stored, `Design::stored` reads it, and a backend table indexed by
signal must go through it. The lints and the metavalue analysis run before and
still see the connection. Connections to an element or a slice, with a
conversion, or to a port whose range must be checked keep their copy.

### 2026-12-24 — Claude — a process holds what it wrote under a condition

`fix/held-writes-hw-default`, on top of `feat/hw-default`, local until the
owner approves a push. A process alone on a vector released it to `Z` whenever
its condition was false, where main and VHDL hold it. Now it drives every
element it writes anywhere, and only the elements it writes nowhere are `Z`,
from the signal's initial value.

The same rule goes by element where several processes write a signal: one that
a process writes alone holds, one that several write is released by each that
does not write it (`NeutralStart::part`). A shared element of an array of
vectors, which was never released, is too.

### 2026-12-24 — Claude — elements of a packed array shown by their types

`fix/array-elements-shown`, on top of `feat/enum-backend`, local until the owner
approves a push. Since an array of vectors or structs is one signal, `{:?}` of
one whose elements are tuples or structs printed one number, and a waveform
showed an enum, a `Logic`, a `real` or an array of an enum in an element as the
bits of its code. Both go by `SourceLayout::composite_element` and the leaf's
own layout again.

Same branch: an element of an array of structs that several contexts write
resolves by the vectors in it. A context that wrote a field of it did not count
as a writer, so the element was undriven, without a word. Still E-P014, where
main resolves: such an element with a scalar or an array among its fields.

Slices of one vector of an array (`r[1][3..1]`) that several processes write do
too: `item_facts` knows a write there by its bits and their codes
(`Place::vector`), where it knew the vector alone.

Three more on writes of bits of a vector in an array (`t[1][0]`, `r[1].b[0]`),
which compile from feat/evaluator-removal on. Each wrote its whole vector back
as it was before the activation, so the last of several won: signals now stage
the bits and their codes alone (`stage_vector_part`). The bits of such a vector
that nothing writes read 0 beside other drivers or an enum field; they are `Z`,
as on main (`release_vectors`). And elements of a `[Logic; N]` that nothing
writes read `Z` where one process wrote others; they keep `U`, as on main.

An element of an array of structs that several processes write resolves by part
now (`composite_parts` in resolution.rs): a vector, one code, an element of a
nested array, each through its own type's `Resolve`, where only a struct of
vectors of one type did and any other got E-P014. A part without a `Resolve`
still gets it. `item_facts` knows a write at an unknown index by its part of
every element (`Place::every`), up to 1024 places, not as the whole array.

### 2026-12-24 — Claude — a delta cycle wakes only what waits for a change

`feat/wake-waiting`, on top of `feat/share-port-signals`. After every commit the
runtime went through the sensitivity list of every process, and the commit
through every signal. As in NVC, a commit now lists what it changed
(`sx_process_changes`, signals and then storages), and the object has the
processes that wait for each (`sx_process_waiters`), so only those are visited.
The runtime keeps its ready, waiting and settling processes in bit sets and
runs them in the order of their ids, as before. A commit skips a block of 64
signals that nothing wrote with one test.

The process ABI is 20: `sx_process_changed`, `sx_process_storage_changed` and
the `sx_process_sensitivity_*` tables are gone.

### 2026-12-24 — Claude — `sx_settle` runs the design's own processes

`feat/settle-with-processes`, on top of `feat/wake-waiting`. An object for
another program's use had a second simulator: `sx_settle` ordered the drivers
derived from the processes and emitted their values again (`sx_comb_*`), beside
the processes themselves. It now runs the processes that wait for a change
until nothing changes, by the same tables as the runtime. The emitter's paths
for driver expressions, their value caches and the capture of foreign calls
across helpers are gone. `Design::drivers` stays for the checks that read it.

### 2026-12-24 — Claude — port connections are assignments, run as processes

`feat/wiring-as-processes`, on top of `feat/settle-with-processes`. A
connection that is not a whole signal (`.a = f(x) + 1`, a literal, a slice, a
field of an array element) was lowered by the evaluator, the last hardware
that was. It is an item of the process lowering now (`Lowering::connect`,
`ProceduralItem::connection`), so it means what the assignment means; the
evaluator's statement and write lowering are gone. A whole signal stays a copy
that port sharing removes. A literal of another length than its port is an
E-P003 at elaboration.

`split_procedural_contributions`: processes that write separate elements of a
resolved signal write the signal itself, each element having one driver, as in
VHDL. Only elements that several write get contributions to resolve.

### 2026-12-24 — Claude — an initializer is one constant, evaluated at elaboration

`feat/initial-values`, on top of `feat/wiring-as-processes`. The initializer of
an entity's or test's `let` was read by a dozen walks over its spelling
(literals of arrays and structs, calls, struct updates, families), each with
its own gaps. `seed_initializer` now evaluates the whole of it at the declared
type with the checker's constant evaluator, as VHDL elaborates a default, and
stores each leaf. What that does not evaluate is an E-P021, a port anywhere
inside included, where a nested one started as 0 (#974). A call that branches or
loops is a constant now.

The evaluator learned the types this needed: ranged numbers
(`integer<1..10>`), a literal in a newtype (`Byte(200)`), newtypes over arrays,
and vector families built from their elements (`States([..])`).

The range check of a part of a signal took bits no wider than the signal as
signed whatever the range: `3` of `integer<0..3>` in an array was `-1`.

### 2026-12-24 — Claude — a test wires its instances as an entity does

`feat/test-wiring`, on top of `feat/initial-values`. A computed connection of
an instance in a test (`.a = x + 1`) was written once, by the test's own
process, where a plain name (`.a = x`) follows. It is an assignment by a
process of its own now (`Design::test_connections`, through
`Lowering::connect`), woken by the storages and signals it reads: wiring is
concurrent, as language.md has it and as in VHDL. The adapter that wrote them
is gone, and with it the literals it dropped (#972). An output may drive a
slice or an element of a test's storage.

A test that relied on a connection keeping its first value sees the new one.
The corpus had one, `entity_alias_connections_test`.

### 2026-12-24 — Claude — one step chooses which functions are called

`feat/inline-choice`, on top of `feat/test-wiring`. Lowering still expands
every call of a value function, and that is what the hardware means. Which of
them native code calls is chosen in one place now, `src/llvm/calls.rs`, on the
finished design after everything else has read it: a function with one call
runs in place, the others are called, and `#[inline(never)]` is always called.
The backend decided it per value while emitting.

A chosen call is a value of its own (`ProcessValueKind::SharedCall`), and what
is no longer read is dropped before the backend's analyses.
`ProcessIr::calls` is empty from there on. `--calls in-place|called` (hidden)
forces the choice either way, to check that no result depends on it. A debug
build calls every function it can.

Functions with loops or an `await` are still expanded while their process is
built.

A shared function that can fail (`a / b`) ran wherever its value was built,
selected or not: `if b == 0 { return -7; } return divided(a, b);` failed on a
division by zero. The caller takes the failure out of the call and latches it
as a check of its own (`Check::Called`), under the activity that selects it.
A guarded call would be rebuilt on every path that reaches it, which has no
end for std's wide floats (#538). A check that is constantly false is no
longer emitted.

A result nothing reads (`abs(-3);`, a `c_int`) lost its width in this step: its
local had it from a value that is now dropped, and the call did not lower. Such
a local is as wide as what it is declared with.

## 2026-12-24 - Bob: ranges are checked where a value is held in part or passed (#975)

`integer<0..255>` was checked only where a whole local, storage or signal is
written. A struct's field, an array's or tuple's element, a parameter, a
result and a value function's `let` took any number: 300 was 44 in a packed
field and 300 elsewhere. `src/ir/lower/source_processes/ranges.rs` now wraps
such a value in a `CheckedIndex` with `value: true`, which reports a value
rather than an index and is dropped where the range is known. Arguments and
results are checked outside a shared body, so it stays shareable. The process
ABI is 21: the runtime reads `sx_index_site_value`.

A ranged field read into a wider integer (`c = h.b`) had no native lowering;
it widens by its range, as a local does.

Open: a type argument keeps no range, so `Vec<Byte>` and `Option<Byte>` take
any integer. An argument of a recursive value call is not checked.

## 2026-12-24 - Bob: runtime arrays inside other values are values (#945, #954)

A `Vec` in a fixed array, tuple or struct, or in another `Vec`, is a 64-bit
handle, and three places took the handle for the value:

- `==` compared handles, so equal arrays were unequal. The CFG now expands the
  element type's own `eq`. An active function is keyed by the type of its
  store as well (`InlineFunctionKey::store`), since `eq` of a `Vec<Vec<T>>`
  uses that of a `Vec<T>`. At most 8 instances nest.
- `let b = a;` of a `[Vec<T>; N]` shared the elements: writing `b` changed
  `a`. `copy_store_fields` now goes through fixed arrays too.
- A slice of a `[String; N]` or `[Vec<T>; N]` did not lower.

`std`'s `Vec<T>` still wants `T: Eq` as soon as a `Vec<Vec<T>>` is used, even
where nothing is compared.

C writes to an element of a runtime array, or a part of one, were lost: the
pointer was to a temporary. `normalize_value` now passes a copy and stores it
after the call (`element_for_c`).

`print!("{}", t == u)` of tuples printed `1`; it is a `Bool`.

## 2026-12-24 - Bob (function calls): shared functions with equal bodies are one

`src/llvm/calls/merge.rs`: lowering builds a shared function per signature, and
a literal argument, which has no layout, gave another signature than a variable.
The step that chooses the calls first makes functions with equal bodies one, by
the number of what each value does: its operation, width, type, layout and, for
a value that reports where it is, its place in the source. A debug build keeps
each copy.

An `integer<0..9>` passed to a shared function did not compile ("declares
packed width 64, but its layout requires 4"): the parameter has the whole width
of its type and now has it in its layout too.

## 2026-12-24 - Bob (function calls): the step decides which functions are worth calling

`SHARE_ABOVE_VALUES` is gone. Lowering lists every call that could be one of a
shared function, except of a body no larger than the call, and
`src/llvm/calls.rs` compares: one copy and its calls against the expansions,
in values computed at run time and as often as blocks compute them. A call over
constants runs in place, where the builder folds it. A call whose argument or
result is an aggregate built in place is never made.

A function that reads an attribute of its receiver's signal (`self::event`) is
no longer shared: a parameter is a value.

With `-g` a function is called when its body is worth a frame, however often it
is called, as before; that rule is now in the step too.

## 2026-12-24 - Bob (function calls): a range stop ends with its test

- Found while giving asserts in called functions the same way out: the flag a
  ranged local's failed check sets (`range_stop`) was never cleared, so the
  next test in the program ended at its first index or division check and was
  reported as passed, whatever came after it. `sx.process.reset` clears it now
  (`tests/ranged_local_write.rs`).

## 2026-12-24 - Bob (function calls): functions with loops are called

A function the value graph cannot hold was expanded into every process that
calls it. In a testbench its first call of a signature now builds a body: a
`ProcessCfg` the scheduler never runs (`ProcessActivation::Called`, after all
other processes), over locals that stand for its parameters. A call is a
`ProcessValueKind::BodyCall`, only ever what a `Declare` starts with, so it
runs once and where it is written. Native code has one internal function per
body, its locals in its activation.

- A body reads and writes nothing but its own locals, never waits and drives
  nothing; it may assert, warn and print. Others are expanded as before, and
  so is everything in hardware and with `-g`.
- `src/llvm/calls/bodies.rs` puts the blocks back in place where that is less
  code, by the sizes the value functions are judged by.
- A failed check ends the body, and each caller leaves by the same latch.
- `mark_known_locals` follows calls: a parameter only ever given known
  elements keeps no codes.
- The tables of the runtime list only the processes it runs.

## 2026-12-24 - Bob: calls shared by a tuple comparison go with their attempt

`draw() == (a, a) and draw() == (b, b)` crashed the compiler, and a third one
made it take memory without end (42 GB, then the kernel stopped the session).
`truncate_process_values` dropped the values of an abandoned attempt but not
the entries of `shared_calls` naming them, so a comparison could read itself.
A cache that holds value ids must be cut there.

Run `sioxc` on probes under a memory limit, not only what it builds.

## 2026-12-24 - Bob (waits): a condition is tested when what it reads changes

A process at `await <condition>` was woken by every change of the design and
tested its condition each time. 200 processes waiting beside a running clock
spent 97% of a run on it (11.2 s, now 0.32 s). As VHDL's `wait until` does, a
wait now has a sensitivity of its own: `src/ir/sensitivity.rs` collects what is
read from where the condition is tested to the next suspension, and
`sx_condition_offsets`/`_processes`/`_blocks` list the waits under each source.
What a reactive process is sensitive to comes from the same module.

A condition that calls the host or C may change with anything and is still
tested after every change. A condition that prints does so less often. The
process ABI is 22.

## 2026-12-24 - Bob (ranges): type arguments keep their range (#975)

`Vec<Byte>` and `Option<Byte>` took any integer. The checked type of an
argument has no range, so it is restored from the declaration, as for struct
fields (`apply_process_declared_ranges`), and values stored into a runtime
array are checked against its element's (`ranges::stored`, `stored_part`).
Assigning a whole `[integer; N]` to a `[Byte; N]` checks each element.

`Holder { .o = None }` and `.o = Some(3)` did not lower: the literal a call
makes now takes the field's layout, as one written there does.

Open: a whole `Vec<integer>` assigned to a `Vec<Byte>` is not checked, nor is
an argument of a recursive value call.

## 2026-12-24 - Bob (one body for equal instances): a signal's state is found through tables

Every signal had its own stage helper, and its own lines in the commit, the
reset and the word readers. That was most of the LLVM IR of a design with many
instances: 64 registers made 81884 lines, of which 15% were processes.

`emit.rs` now writes such code once for each *shape* (how a signal is held, and
whether it has a range) and looks up the rest in constant tables
(`sx.signal.place` or `sx.signal.offset`, `.width`, `.shape`, `.low`, `.high`).
A `Slot` is a signal known when the code is written, or one of a shape whose
id is a value. The commit is one loop over blocks of 64 flags. The stage
helpers are one per width and take the signal's id first:
`sx.process.stage.i8(i32 signal, i8 value)`. The reset copies one constant
image.

`sx_set`, `sx_read`, `sx_set_word` and `sx_settle` still have code for each
signal; a test executable does not contain them.

## 2026-12-24 - Bob (one body for equal instances): equal hardware processes share a body

`src/llvm/process/shared.rs` compares the hardware processes on the Process IR,
with their values and signals numbered in the order they are first reached.
Equal ones have one function, `sx.process.body.N`, which gets the signals that
differ as `i32` ids. `sx.process.N` of each is a call of it. Constants, widths,
ranges, companions and the places failures are reported at are part of the
comparison. Processes that wait or have a delayed write do not share, and a
`-g` build shares nothing.

Code for a process must therefore get a signal's id from `signal_operand`, and
the place of a local from `state_slot`, never as a constant or a global of its
own. `process_state` is the one list of what a process keeps.

The strings of a table are written once each, and signals of one enum share
their list of waveform symbols. The process ABI is 23: `sx_wave_signal_symbols`
gives the list of each signal.

## 2026-12-24 - Bob (ranges): whole values are checked too (#975)

A `Vec<integer>` assigned or passed to a `Vec<Byte>`, and a `Pair<integer>` to
a `Pair<Byte>`, went unchecked: only the elements and fields written one by one
were. A runtime array is tested by `sx_runtime_array_in_range`
(`ProcessHostValueOp::ArrayInRange`), a struct field by field. Parameters of
any type are checked, not only integers. A value whose own ranges already fit
(`ranges::own_layout`) is not tested, so a `push` does not read the array again.

## 2026-12-24 - Bob (function calls): merged with one body for equal instances

A called body is written as a shared one is: its function is
`sx.process.body.N` and keeps its own state in slots (`keeps_state`), so
`declare_state` and the reset have nothing of it. The comparison of
`shared.rs` leaves it out: no entry stands for it. Two processes that call are
equal when they call the same body. `sx_settle` runs scheduled processes only.

## 2026-12-24 - Bob (function calls): recursion with loops is native

A call of a function whose body is being built calls that body
(`CalledBodies.building`), if its type arguments and what it takes are the
same. Such a body asks for stack room first, as a recursive value function
does, and is never put in place. So a type that holds itself through a `Vec`
compares by value; a body may read through runtime handles, not write.

The frame stack stays, for recursion that waits, drives, calls C or writes a
parameter, and for `-g`. There a body, without debug information, runs only
what no frame can. Recursion with loops now ends at the native stack (about
320000 deep for a small function, was 500000), and the message names the
function.

## 2026-12-24 - Bob (function calls): written receivers and parameters

A called body may write its parameters and the arrays they hold. It returns
what it leaves in each beside its result, as fields `result` and `written.N` of
one struct, and the caller assigns those right after the call. No value hides a
write that way: the reducer and the emitter see a call and assignments. Expanded
are a call that writes a signal, a place with a range, an element of a runtime
array, or a place another argument reads too, and a recursion that writes.

A procedure without a result, called as a statement, runs its body too
(`run_procedure_body`). Bodies are found by layouts without their spans
(`shape`): each `let` writes its type anew.

## 2026-12-24 - Bob (wiring): connections and resolution are processes from the start

Lowering made a list of `Driver`s for whole-signal connections and resolved
signals, and `ir/derive.rs` turned it into processes. Nothing else came from
it: `event_blocks` was never filled. `source_processes/wiring.rs` now builds
those processes itself, from `ItemBody::Copy` and `ItemBody::Resolution`, and
the lints read `ItemFacts`, which every item has. Gone are `Design::drivers`,
`event_blocks`, `processes()`, `ir/derive.rs`, `element_loops` and
`element_order`. A vector resolves in one step on its planes
(`ProcessBinaryOp::Resolve`), a scalar through a table, a type's own `Resolve`
by its body.

The evaluator (the expression side of `Lowering`: `calls.rs`,
`expressions.rs`, `values.rs`, `writes.rs`, `source_operators.rs`,
`source_array_ops.rs`, `source_values/reconstruct.rs` and more) has no caller
after this. It goes in the next commit. For the RTL conversion
(`docs/proposals/one-pipeline.md`): `6f96a75b` is the last commit where it
runs, driver list included; this one, "Build connections and resolved signals
as processes", is the last that still has its code.

## 2026-12-24 - Bob (wiring): the evaluator is gone

Only a removal: code that nothing called since `05a68312`, the tests that had
only that code as their subject, and the `Lowering` tables that were filled and
never read. `05a68312` is the last commit that has the code, `6f96a75b` the
last where it runs; the RTL conversion can take it from there.

## 2026-12-24 - Bob (wiring): connections take no delta cycle

A port connected to a part of a signal or a conversion of it (`.a = b[3..0]`,
`.a = signed<8>(b)`) got its value a delta after the signal, so a clock
through `.clk = ck[3]` came later than the data it samples. VHDL has a port
association in the update of the signal itself (NVC: `SOURCE_PORT` in
`rt/model.c`). `sx_process_commit` now runs those processes, whole connections
that are not shared and resolutions (`ProcessRegion::Wiring`) after it
published the signals, each after those that write what it reads
(`ir/wiring.rs` for the order, `llvm/emit/wiring.rs` for the code). The wires
to run come from the commit's list of changes. `sx_settle` does the same.

An expression, `.a = b + 1`, is a process and keeps its delta, as in VHDL. A
loop of wiring runs as processes do, so the delta limit catches it. The new
activation code 4, "run by the commit", raises the process ABI (24).

All wires share one piece of code; what differs between them is in tables
(`sx.wiring.*`). A new thing the commit must know of a wire goes there.

## 2026-12-24 - Bob (function calls): merged with the wiring

A connection that is one call (`.a = f(b)`) is wiring, so the commit runs it,
outside any process. That is no matter for a called body, but the frame stack
(recursion that waits, drives or writes, and all of it with `-g`) belonged to
the current process and refused: wires now have the last stack together, since
none waits with a frame in use. The scheduler's view, which `choose_calls`
derived again, is gone, so it returns nothing.

## 2026-12-24 - Bob (function calls): what the first gate of written parameters found

- A slice of an unpacked array (`swap(arr[0..1], arr[2..3])`) is a parameter
  written back by elements: such a call is expanded.
- `store_layout` (was `store_field_layout`) knows a local by its layout too: the
  `self` of a body has the type of a runtime array of unknown elements.
- A match warns of a metavalue in a body too, if its caller is a process
  (`CalledBodies.warns`); since bodies came it did not.
- `standalone_body` refuses a field that its parameter does not lay out, a
  view's: with `--calls called` that had no native code.

## 2026-12-24 - Bob (ranges): ranges and called functions merged (#975)

What a function passes itself is checked where the call is lowered: such a call
is never expanded, which is where any other's arguments are. A sum type copied
whole is checked by its tag (`ranges::payload_in_range`), and a runtime array of
structs by the place of each integer in an element (`ranges::placed`;
`ArrayInRange` takes a first bit and a width). The compares of a range check are
`Bool`: untyped, one kept over a call had a local without a width.

Open: in a runtime array, a sum type (`Vec<Option<integer>>` to
`Vec<Option<Byte>>`) and an array held by a struct are not checked.

## 2026-12-24 - Bob (found): one evaluator for the constants lowering still folded itself

Touches `src/types` (consteval, constants, patterns), `src/ir/lower`
(initializers, source_processes, format_bounds) and `src/elab.rs` for sections 3
to 5 of docs/proposals/compiler-foundations.md. Literal typing stays with
`fix/oversized-literals`.

## 2026-12-24 - Bob (found): names after resolve, and the syntax passes per module

The passes before resolve that know a library type (`Option`, `Result`,
`Default`) or a declaration of the program now ask `syntax/lang_names.rs` and
`syntax/item_names.rs` by module; core's `Option` and `Result` carry
`attr lang`. Touches `syntax/{sum,try_op,methods,macros,generate}.rs`, one arm of
`resolve.rs` (`builtin # print` is not looked up in the program's scope) and the
call rules of `types` and `source_processes.rs`.

## 2026-12-24 - Bob (docs): finished proposals are deleted

`conversions.md`, `one-pipeline.md` and `packed-storage.md` are implemented and
gone from `docs/proposals`, as the owner asked; `git log -- docs/proposals` has
them. Open points moved to `rtl-interface.md` ("Open questions") and the board.
`alloc.md`, `rust-core-std.md` and `compiler-foundations.md` follow when their
work lands. A comment says what the code does, not which proposal it came from.

## 2026-12-24 - Bob (test environment): starting

On `feat/finish-harness`: `now()`, `assert_eq!`/`assert_ne!`, `matches!`,
`unreachable!`, `todo!`, `fs::write`/`append`, `std::env::arg`,
`#[should_fail]`/`#[ignore]`, `write!` on a `String`. Touches
`core/macros.siox`, `std/{sim,fs,env}.siox`, `runtime/`, the macro expander and
the runtime-call part of the process lowerer. The process ABI becomes 25,
shared with the runtime array work.

## 2026-12-24 - Bob (test environment): items done, gate to come

`extern "runtime"` declares a function of the simulation runtime in `std`
(symbol `sx_runtime_<module>_<name>`); a failing argument of one stops the
process before the call. `lower_tuples` also splits the comparison of
`assert_eq!` and turns `write!` on a `String` into an assignment. The process
ABI is 25. Fixed on the way: the text of an enum value evaluated every
variant's text, and names a `match` arm binds and assigns shared one span.

## 2026-12-24 - Bob (vec): `Vec` over store intrinsics, `next()` returning `Option`

Touching `core/intrinsics.siox`, `core/ops.siox` (`Iterator`), `std/alloc/vec.siox`
(`push`, `pop`, `truncate`, `clear`, `VecIter`), the collections' iterators, the
runtime array of `runtime/process.c`, and its lowering (`lower_call`,
`lower_iterator_for`, `ranges.rs`). Process ABI: 25.

## 2026-12-24 - Bob (compiled libraries): proposal, and who does what

`docs/proposals/compiled-libraries.md` replaces section 6 of the foundations; the
owner asked for it and for the work to start. Step 1 is Jeb's
(`fix/library-independence`), step 2 goes with the checker's table copies on
`feat/finish-foundations`, step 3 starts here in new files (`src/library/`).

## 2026-12-24 - Bob (compiled libraries): the format, `src/library/`

Step 3 of `docs/proposals/compiled-libraries.md` on `feat/compiled-libraries`: a
writer and a reader for trees, `Resolved`, `Typed` and sources. Nothing calls it in
a build yet. Every syntax, resolution and type struct that a build keeps after
checking is listed there once, a line per field: a field or variant that is added
elsewhere does not compile until it is added to that list too. One `mod` line in
`resolve.rs` and `types/mod.rs` each; `build.rs` hashes `src` and `core`.

## 2026-12-24 - Bob: foundations, library format and the finished std parts together

`feat/finish-foundations` now holds `feat/finish-library` and
`feat/compiled-libraries` too. `compiler-foundations.md` and `alloc.md` are done and
deleted; what they leave is on the board. The format lists the new fields
(`ImplDecl::associated`, `Typed::change_reads`, `Typed::outside`). Its test also found
that `associated` was filled in hash order, so two builds differed; it is ordered now.

## 2026-12-24 - Bob (std): the missing library items of rust-core-std

Branch `feat/finish-std`. Owns `core/option.siox`, `core/result.siox`,
`core/convert.siox` (`TryFrom`), `core/intrinsics.siox`, `std/bits.siox`,
`std/math.siox`, `std/mem.siox`, `std/text.siox`, `std/alloc/string.siox`, and
adds methods at the end of `Vec`'s impl. Array methods get a new `std` module.
It also changes the compiler where the library showed a gap: `static_overload`
in `src/types/members.rs`, `src/resolve.rs` (inherent impls on kernel types in
core and std), and in `src/ir/lower/source_processes.rs` the width of an inlined
`let` over a parameter's length, of an operator's result and of a literal beside
an open `signed`.

## 2026-12-24 - Bob (std): methods of fixed arrays

`core::array` declares `Array<T>` with `attr lang for Array = "array"`: a fixed
array takes its methods as a runtime array takes those of `Vec` (`contains`,
`position`, `count`, `reverse`, `fill`, `swap`, `sum`, `min`, `max`, `sort`,
`binary_search`). `Vec` gained the ones it lacked, at the end of its impls.
Compiler: a literal passed to a parameter written `T` has the type the receiver
or another argument gives `T`; an enum satisfies `Eq`.

## 2026-12-24 - Bob: std finished, `rust-core-std.md` deleted

`feat/finish-foundations` holds `feat/finish-std` as well, so all three partly done
proposals are finished. The channel between testbench processes moved to
`multiprocess.md`. Two parts were written twice and are one now: the copy of a `Vec`
inside an enum's payload (`copy_stores_where`) and `Option<Self::Item>` in a
trait's signatures (`OwnProjections`).

## 2026-12-25 - Jeb: six fixes in one batch

By agents of mine, reviewed and combined (`int/batch-2`):

- `stop_on_failure` in `llvm/process/checks.rs` is the one test for a failed
  check. Call it between building an effect's arguments and the effect.
- `signal_group` in `llvm/process/places.rs` places the signals a value is held
  in; the fields of a payload enum share bits there, and only the active
  variant's are read. `size_payload_enums` in `ir/ports.rs` sets the width.
- `Checker::type_literals` gives a literal the type its use decides. Radix
  literals are bit patterns (owner, 2026-12-24).
- `ItemNames` is the one lookup of names before resolution; it follows `super::`,
  module prefixes and block-level `use`. Operator tables are per file
  (`parser::FileOperators`). `Module` has a new field, `block_uses`.
- `FastMap` in `diag.rs` is a `HashMap` with rustc's hash, for tables read by
  `Span` or `DefId`.

Open: two modules that give one operator different precedences are an error in a
program that reaches both; `-g` evaluates both sides of `and`/`or`.

## 2026-12-25 - Bob: `int/batch-2` merged into `feat/finish-foundations`

`Names` in `syntax/macros.rs` and `Aliases` in `syntax/try_op.rs` read names with
`LangNames` (on top of `ItemNames`), so a library type is known by its role there
too. `Module::block_uses` is in the library format's list. Its tables take any
hasher. The operators each file sees are not in the format yet: that is for the
step that loads libraries.

## 2026-12-25 - Jeb: units optimized in parallel; derives and private fields

- `llvm/split.rs` divides the module before LLVM optimizes it (#968 redone).
  State only one unit uses stays internal there, small functions are copied
  into each unit that calls them, and constant tables are visible to all. New
  code that shares mutable state between processes costs an export.
- `read_known_signals` in `llvm/emit.rs` replaces calls of the word readers
  where the signal is a constant.
- `resolve::file_modules` is the one map from a file to its module, with the
  files `#[derive]` writes.

## 2026-12-25 - Bob: operator results remembered (Jeb's `perf/remember-operator-results`)

`EnumConstants` keeps what an operator gives for two enum values while the logic
truth tables are computed (`Environment::operator_results`). Next from me: strict
overflow and conversions, in `types/consteval`, `ir/lower` and the arithmetic of
`llvm/process`.

## 2026-12-25 - Bob: `integer` overflow is checked (`feat/strict-numbers`)

- `ir/overflow.rs` says which `integer` arithmetic can leave 64 bits. The list
  of places to report and what emits the checks both ask it, so new code that
  emits `+ - *` of an `integer` must go through `inline_process_binary` or ask
  too. `ProcessLocal::range` holds the numbers a loop's counter can be.
- `arithmetic_can_fail` takes the value now, not its kind: `a + b` can fail.
- `relate()` in `process/checks.rs` knows activities that are constants.
- Needs `fix/debug-short-circuit` (merged in): `-g` evaluated both sides of
  `x == max or x + 1 > 0`.

Next, on top: a value stored without a written conversion must fit, and
`integer(s)` of a `signed` is its value.

## 2026-12-25 - Bob: a stored number must fit (`feat/strict-conversions`)

- `Typed::stores_number(span)` marks an `integer` stored in an `unsigned` or a
  `signed` without a written conversion; `stored_number()` in `ir/lower` checks
  it with `ProcessUnaryOp::Fits`. `WordToNumber` is `integer(v)`/`natural(v)`.
  Both are new operations: a `match` over `ProcessUnaryOp` needs them, and they
  can fail (`ArithmeticFailure::VectorRange`, case 4 in `runtime/process.c`).
- std must write a conversion where it drops bits on purpose.

## 2026-12-25 - Jeb: array loops in hardware; -g evaluates as other builds do

- A hardware process lowers `for e in v` through the loop that tests and
  functions use. A generate over a constant array becomes the loop over its
  indices in `syntax/generate.rs` (`index_arrays`), before resolution.
- `settle_procedural_companions` runs before `mark_known_locals`: a local's codes
  come from the signals it is given.
- With `-g`, a caller builds an argument that can fail before the call, takes out
  the failure and passes it beside the value (`Failure` in
  `llvm/process/debug/inline_values.rs`); the body records it where it reads the
  argument. A new kind of recorded failure must be added there.

## 2026-12-25 - Bob: compiled libraries are loaded (`feat/library-loading`)

- The frontend runs in units over one growing session (`CheckedUnits` in
  `compiler.rs`): `core` and `std`, each `--extern` library, the program.
  `resolve_mounted_modules` and `check_unit` take what was done before; a pass that
  walks all modules must skip `resolved.is_imported(module)`, unless it runs after
  checking.
- The passes before resolution see other units as an outline without bodies
  (`library/outline.rs`). A pass that needs something of another module's body must
  have it added there.
- `Recorded`: what a generic body says itself stands; instantiations fill gaps only.
- `SIOX_LIBRARY_CORPUS=DIR cargo test --release --test checked_units -- --ignored`
  compares every program both ways. Run it after adding a table or a field.
- `-g` with a method on an enum with payloads stopped the compiler
  (`llvm/process/debug.rs`): the variants were copied one after another.

## 2026-12-25 - Jeb: operators run their own body; vectors stop at a division by zero

- `selected_operator_value` (`ir/lower/source_processes.rs`) is the one way to
  lower an operator's impl: inlined, or an ordinary call when the body is no
  value. `own_operator` says when a symbol is the kernel's operation: in that
  operator's own body only. `inline_functions` is ordered, innermost last.
- `>>` on `signed` stays the kernel's shift (`is_word_shift`); std's `Shr` body
  serves constants.
- Std divides by zero nowhere: `float` returns before its internal divisions.
- `each_field` (`llvm/process/debug.rs`) walks a struct's fields for the
  debugger's copy, the variants of a payload enum over the same bits.

Open: a constant vector division by zero still folds to 0 (follows).

## 2026-12-25 - Bob: `core` and `std` are stored as checked (`feat/compiled-std`)

- `compiler/standard.rs`: the first build writes them to the cache directory, later
  ones read them. The name of a file has the compiler build in it, so a change to
  `src`, `core` or `std` never meets an old one. `SIOX_CACHE_DIR=` turns it off, for
  instance to debug the checking of `std` itself.
- `SIOX_LIBRARY_CORPUS=DIR cargo test --test checked_units -- --ignored` now compares
  that form as well.

## 2026-12-25 - Jeb: failures are reported at the call (`feat/track-caller`)

- In a `#[track_caller]` function a span's `expansion` numbers an entry of
  `ProcessIr::tracked` (`Span::TRACKED`): the caller, and the expansion it had.
  `tracked.reported(span)` is where a failure goes, `tracked.written(span)` the
  span as the source has it: a new report of a failure, or a lookup by the span
  of a `Call` value, needs one of them. File and offsets are unchanged.
- `push_value` tracks what can fail (`tracked_value`) by `context.caller`; a new
  kind of value that can fail must be listed there. Instructions are tracked once
  at the end, by the inlined call their block is in.
- A body that calls share takes its caller as its last argument
  (`llvm/process/callers.rs`), the number of the call in `Design::callers`. The
  tables of the sites start with the callers where a body needs them.
- Every std function that fails on what it is given should have the directive.

## 2026-12-25 - Bob: `--crate-name` names the root module; `--emit object,metadata`

- For Wafer, which compiles each dependency once (`feat/library-names`).
- `compiler.rs`: `Names` is how a file with other names in this build is read, for the
  scans (`scanned`) and for the parse (`parsed`). The entry uses it as dependencies do.
- `CompileRequest::root_name` renames the entry's root; the crate identity alone does not.

## 2026-12-25 - Bob: the logic tables of `std` are kept (`feat/stored-tables`)

- `ir/logic_tables.rs` and `store_codes`: the tables of `Logic` and its like come from
  `std-<hash>.tables` in the cache directory if all operators of the type are in `std`.
  An operator that is added to `LOGIC_OPERATORS` is covered; anything else a table comes
  to depend on must be added to `kept_logic_table`.
- `lower_with` is `lower_in` with those tables.

## 2026-12-25 - Bob: compiled libraries for the language server (`feat/library-readers`)

- A compiler's build number (`build.rs`) is a hash of its sources without the features,
  and a library's target is `ToolchainInfo::host`, not LLVM's triple: siox-lsp is built
  without LLVM and reads what `sioxc` wrote. When libraries get machine code, that needs
  a key of its own.
- `cache_directory` moved from the driver to `siox::compiler`.

## 2026-12-25 - Bob: narrow elements are stored alone (`perf/element-writes`)

- `store_place_alone` (`llvm/process/writes.rs`) now takes elements that are no whole
  bytes too: `words::store_window` changes the one or two words in memory that hold them,
  by the same `changed_words` as `write_window` does in a register.
- Measured against the build before strict numbers: `Logic` arrays 15.5 ms then, 26 with
  the checks, 7 now. Recursive functions lost 5%, not the 20% that an earlier table said:
  that was measured on a busy machine.

## 2026-12-25 - Bob: chosen literals take the operand's type (`fix/operand-literals`)

- `type_chosen_operands` and `record_chosen` (`types/operators.rs`): an operand that an
  `if` or `match` chooses among character or text literals is recorded with the type of
  the other operand, so lowering needs no rule of its own. `is_contextual_literal` is now
  also true for such an `if` or `match`.

## 2026-12-25 - Jeb: arguments and lets always run; newtypes convert; unused_variable

- A call run in place lists what must be evaluated before its body: `given`
  (arguments) and `written` (`let`s) on `ProcessValueKind::InlineCall`, whose
  `source` is an `Option` now (`None`: the rest of a body after its `let`s). The
  backend drops what cannot fail; `ir::overflow::arithmetic_can_fail` decides.
- `attr short_circuit = true;` on an impl (core and std only, read by lang role)
  marks the operators that skip their right operand.
- `lower_newtype_of_another` (`ir/lower/source_processes.rs`): a newtype's
  constructor, and a conversion of its value, go through the base's conversion.
- A constant that fails has a `Reason` with a `failure()`; constants, generate
  conditions, widths and initial values report it once, at the user's constant.
- `syntax/unused.rs` is the `unused_variable` lint, run at the end of macro
  expansion; `DiagnosticSink::hold`/`release_held` keep its warnings back until
  checking ends and drop them when there is an error.
- `usable_index` (`ir/reduce.rs`): an index known to be out of range keeps its
  value where it is used a second time.
- A `time` literal is checked against the signed range where it is written
  (`types/expressions.rs`); only the whole delay of `await`/`after` is unsigned.

Open: a pattern that names an imported variant (`Some(Idle)`) still binds a new
name; a failure at compile time in a `#[track_caller]` function names the library.

## 2026-12-25 - Bob: a commit visits what changed (`perf/commit-changes`)

- `mark_staged` (`llvm/emit.rs`) lists a signal at its first pending write; the commit goes
  over that list, in the order of the writes. Of several range failures in one commit the
  lowest signal is still the one reported (`Publish::Staged`).
- `old` and `event` are put back at the start of a commit for what `sx_process_changes`
  still names from the last one. Whatever changes `cur` must therefore record it there.
- `replace` copies a signal between planes for a whole shape. `load` cuts to the width of
  the signal that stands for the shape: not for copying.
- Process sets in `runtime/process.c` have a summary word level.

## 2026-12-25 - Bob: a declared value is no event (`fix/initial-value-events`)

- `sx_runtime_run_test` ends initialization with a commit of nothing: what the
  initializers of a test stored has no event and no older value, as an entity's own
  declared values, which are in the reset image, never had.

## 2026-12-25 - Bob: a clocked process wakes for its clock alone (`perf/delta-cost`)

- `ir/sensitivity.rs`: `of_blocks` lists what the blocks read that are reached without an
  event (`outside_events`, `needs_event`). The callers in `source_processes.rs` are as
  they were. A process that suspends keeps every read.
- `sx_design_fault` (`llvm/emit.rs`): one generated test for the scheduler after each
  process, in place of three calls; `sx_design_failure` in `runtime/process.c` names it.

## 2026-12-25 - Bob: signal aliases, step 1 (`perf/signal-aliases`)

- `docs/proposals/signal-aliases.md`: what can be one signal with what it is connected
  to, what is left in the corpus and why, and the steps. Step 3 (an array signal per
  element) changes how lowering stores arrays: not started, to be planned with Jeb.
- `ir/ports.rs`: a port without a companion of codes is shared with a signal that has
  one. `redirect` then adds that companion to what the port's readers wake for.
  Nothing else changed: the debugger and the waveforms already ask the stored signal
  for its codes.
- `bound_together` (`ir/ports.rs`): the input ports one variable of a test drives with
  the same part of itself are one signal; the variable keeps one binding to it. Found
  on the way, not changed: an `integer` variable of a test on an `integer<0..5>` port
  stops with "no native lowering for this process code yet" at its initializer.

## 2026-12-25 - Jeb: pattern names, let scope, lints in written code

- `imports::name_patterns` (`syntax/imports.rs`) resolves a pattern's names
  through the module's import plan at the end of macro expansion: a variant or
  constant in scope is matched, anything else binds. `Pattern::constant` is the
  one value a constant pattern matches.
- `syntax/locals.rs` (was `unused.rs`) walks locals once: the `unused_variable`
  lint, and a `let` whose name is mentioned above it in its block gets an internal
  name (`x#s1`), so `let x: T = x + 1;` reads the outer `x`. Messages print the
  written name; the debugger still shows `x#s1`.
- `generated_files` (`compiler.rs`): every file the compiler wrote (its name
  starts with `<`) and every unit checked earlier is on the list of files that
  get no lints.

Open: `match Some(7) { .. }` on a constructor call, an untyped constructor nested
in a tuple in a constructor, and a `static let` read above its declaration have
no native lowering.

## 2026-12-26 - Bob: an array of wires is a signal per element (`perf/wire-bundles`)

- `ir/bundles.rs` (new): `split_wire_bundles`, called first in
  `share_connected_signals` (`ir/ports.rs`). In a test, an array of vectors that every
  value names as `Index { base: Signal, index: Number }` gets a signal per element;
  those values become the element's `Signal`. `ProceduralItem::writes`, `registers`
  and `parts` and the sensitivity of the readers name the elements afterwards.
- The array's own signal stays, renamed `w$packed`, in `metavalue_temps`; its layout is
  `LayoutKind::Array`. Not split: arrays in a design built as an object, anything
  named whole or by a run-time index.
- Arrays of structs too: a signal per stored leaf (`w[3].i.n`), made as
  `add_layout_signal` makes one of that kind; `Field` chains on the `Index` name the
  leaves below. `ports::copy` now gives the pairs of a struct-to-struct connection
  (`Signal` group to `Signal` group), shared where every pair can be.
- Nothing in lowering, `llvm/` or the runtime changed.

## 2026-12-26 - Bob: a test's variable between instances only observes (`perf/observed-variables`)

- `ir/ports.rs`: `observed_inputs` drops the `In` bindings of a storage that also has an
  `Out` binding, where a connection copies that output to the input and no process
  writes the storage (`written_storages`: assignment targets outside the declarations,
  anything a call or a runtime operation other than print, assert and warn can reach).
- Same file: a connection whose port has a companion and whose source has none is
  shared now. The source takes the port's companion (renamed, starts clean), and what
  woke for the source wakes for it.
- Stacked on `perf/wire-bundles` (#1078).

## 2026-12-26 - Jeb: derived operators for newtypes; ranged numbers convert

- A newtype has only the operators it defines or derives (owner, 2026-12-25); the
  checker reports "no `/` for `S`" with the derive as its edit. `syntax/macros.rs`
  writes the operator impls; `Xor` writes `BinaryOperator<"xor", S, S>`. The
  lowering that compared newtypes through their base is gone.
- `Design::testbench_drives`: a test variable on a port of another range gets a
  net of its own type, and a connection copies between the two with the port's
  check. `Design::test_connected`: the statements of a test that became
  connections, exactly. No new field in `Signal`; `alike` is unchanged.
- A ranged number is extended by its source's sign (`llvm/process/entry.rs`), and
  hardware-to-hardware connections read the source by its own sign
  (`source_processes/wiring.rs`).

Open: in hardware `c[x] = C { .. }` with a run-time index is still dropped; in a
test `let c: C = { .a = x }; c.a = 1;` takes one of two drivers; `real` ranges are
not checked.

## 2026-12-26 - Bob: an array handed whole to a port is split with it (`perf/array-ports`)

- `ir/bundles.rs`: `link` takes a Wiring process that copies one whole candidate array
  to another stored like it (`ports::copy`, now `pub(super)`). Such a connection no
  longer keeps both whole: `keep_named_by_element` returns the links, the two ends
  are split together or not at all (a loop until nothing changes), and the copy's two
  values become the groups of all leaves, by position. The connection's item
  (`writes` without `parts`) is told from other writers by the span and target of its
  process, and writes the elements its process assigns.
- Same file: the constant index of an `Index` is read as a signed word, so `w[-2]`
  names an element.
- Nothing else changed; `ir/ports.rs` only exposes `copy`. Not on main until Jeb's
  ranged set is in (Jeb asked for main to stay still).


## 2026-12-26 - Bob: house rule 10, VHDL is the mirror

- The owner asked for it as a rule (2026-12-26: "Always keep vhdl as test mirror. Do not
  deviate from it's logic", then "Add the vhdl parallel as a rule as well"). It is
  `HOUSERULES.md` section 10, on `perf/array-ports` with #1080: behaviour is VHDL's, delta
  cycles included; how it is compiled is free; a deliberate difference is the owner's and
  is documented, anything else is a bug.

## 2026-12-26 - Bob: the simulation loop (`perf/sim-loop`)

- `docs/proposals/simulation-loop.md`: what a delta cycle costs by instruction (chain of
  16: 514, of which the process 27; 1,000 counters: 590 a counter and clock cycle, of
  which the processes 15) and four steps to cut the kernel's share without moving a
  delta cycle. The owner decided on 2026-12-26 that VHDL stays the mirror: no alias for
  `q = r;`, no merged schedule.
- I take `runtime/process.c` (`sx_runtime_run_test`, `sx_wake`, the ready sets) and the
  commit in `src/llvm/emit.rs` (`process_staging`, `commit_signal`) for these steps.
  Tell me before changing the scheduler loop or the commit there.


## 2026-12-26 - Bob: the scheduler's entries (`perf/sim-loop`, steps 1, 2 and 5)

- Correction to my entry above: the processes of the 1,000 counters are 66 of the 590
  instructions, not 15.
- `runtime/process.c`: one record for each process (`sx_process_state`), a plain process
  is called and woken without the tests; `sx_condition_count` (new, from
  `llvm/process/metadata.rs`) skips the condition lists.
- **The process entry of the runtime ABI has a second argument**:
  `uint8_t entry(uint32_t resume_block, const uint32_t *signals)`, called with
  `sx_process_contexts[process]` (new table beside `sx_process_entries`). The processes
  of a group in `llvm/process/shared.rs` have one entry, `sx.process.run.N`, and a list
  `sx.process.given.N` each; a process that shares nothing has `sx.process.N` and a null
  list. Whoever calls an entry (`emit.rs::settle`, `emit/wiring.rs`, the C harnesses in
  `aot.rs` and `tests/aot_object.rs`) passes the list.
  `PROCESS_ABI_VERSION` and `SX_PROCESS_ABI` are 26.


## 2026-12-26 - Bob: what does not change is not staged (`perf/sim-loop`, step 3 in part)

- `src/llvm/emit.rs`: `sx.process.stage.iN` lists the signal for the commit only if the
  value differs from `cur` or the signal is listed already (`sx.process.mark.changed`);
  `pending` is written as before. `sx.process.stage.range` lists a ranged signal always.
  The word and masked helpers are as they were. Anything new that stages a whole value
  and needs the commit to see it unchanged (a check at commit time) must list it itself.

## 2026-12-26 - Bob: a met `await` goes on in its delta cycle (`fix/await-in-its-delta`)

- The owner called it a bug that a test process saw a register after the edge it waited
  for. NVC (1.23.1, now installed here) shows the value from before the edge:
  `tests/mirror/await_in_its_delta.vhd` beside `tests/await_in_its_delta.rs`, which runs
  NVC where it is installed.
- `src/ir/lower/source_processes.rs`: the met path of an `await` no longer ends in a
  `Settle`. It ends in `ProcessSuspendOp::AwaitMet` (replaces `SettleAwait`), which goes
  on at its resume block without returning to the scheduler; with a timeout it calls
  `sx_runtime_await_met[_signed]` (replace `sx_runtime_settle_await[_signed]`) to disarm
  the timer. The block also ends the condition for `sensitivity::of_condition`.
  `PROCESS_ABI_VERSION` and `SX_PROCESS_ABI` are 27.
- Four programs of siox-tests read a count right after an edge and are rewritten
  (`await_forms_test`, `await_unmet_test`, `counter_test`, `generate_shape_test`); the
  same branch name there and in siox-paper.
- Three more differences from VHDL remain, measured against NVC and with the owner:
  a level condition that holds is not waited for, the design settles after each write of
  a test, and a timed wait that ends where an update is due sees the update.


## 2026-12-26 - Bob: a test is a VHDL testbench (`fix/tests-as-vhdl`)

- The owner, on the three remaining differences from VHDL: "Fix the differences". All are
  measured against NVC; `tests/tests_as_vhdl.rs` with `tests/mirror/tests_as_vhdl.{siox,vhd}`.
- **A storage that is a signal has a seen value** (`src/llvm/process/flags.rs`,
  `signal_storages`): a `let` of a test with bindings, with two processes using it, with a
  process sensitive to it or with `::event`/`::old` read. Processes read
  `sx.process.storage.seen.N`; they write `sx.process.storage.N` as before; the storage
  commit copies one to the other and keeps what was seen as the value before
  (`keep_storage_snapshot` no longer does for these). A declaration's write is copied at
  once (`publish_storage` in `entry.rs`). A storage one process alone uses, and a
  `<static..>` one, is as it was. Whoever reads a storage in emitted code takes
  `storage_read_name`, whoever writes it `storage_state_name`.
- `src/ir/lower/source_processes.rs`: no `Settle` after a write, a declaration or an
  instance; a condition `await` enters at its wait. The only `Settle` left is the
  `await true` that `syntax/methods.rs` adds before a method's result is read, known by its
  generated file.
- `runtime/process.c`: a timed process is no longer put behind the hardware
  (`timed_ready` is gone); the processes of the test are made ready with the hardware at
  the bootstrap.
- `src/ir/wiring.rs`: every wire that reads a test's storage runs after the storages have
  their values, not only one that reads a storage with the value of an output. A connection
  that calls a function (`.a = twice(v)`) read the seen value a commit early and was a time
  step late.
- `scripts/check-vcd.py` (7 profiles) and `scripts/test-gdb.sh` (the wide design is read at
  its second wait) expected the old timing: no value shows between two writes without a
  wait, and stimulus written at time zero is what a waveform holds at `#0`.
- Open, seen on the way: `x::old` read a while after a change gives the present value,
  VHDL's `'last_value` the one before the last change. At the change they agree.
- Left behind: `Typed::change_reads` is collected and stored in libraries but no longer
  read (`reads_change` is gone); it can go with the next change of the metadata.
- A test written for the old timing needs a wait before it reads the design at time zero
  and between a stimulus and its check. About 40 tests here and 30 programs of siox-tests
  were brought in line; Jeb's agent does the same for the tests of their open set.

## 2026-12-26 - Bob: `::old` is VHDL's `'last_value` (`fix/old-as-last-value`)

- The owner, asked whether `x::old` should follow `'last_value` or stay the value before
  the present delta cycle: "yes pls" (follow VHDL). `tests/old_as_last_value.rs` with
  `tests/mirror/old_as_last_value.{siox,vhd}`, compared with NVC.
- `src/llvm/emit.rs`: the commit no longer copies `cur` to `old` for what the last commit
  changed; `advance` (was `replace`) publishes a signal and, where it changes, puts what
  it held in `old`. The reset fills `pending` from the initial values: `sx_settle` takes
  what differs from `pending` as an event of `sx_set`, where it compared with `old`.
- `src/llvm/process/flags.rs`: the storage commit writes a signal's `.old` only when the
  commit changes it; a declaration's value is also its value before.
- `src/ir/lower/source_processes.rs`: the event of an element or field that has no signal
  of its own (`xs[0]::event`) was "differs from its old value". That holds for good now,
  so it is the signal's event and that.
- A value several signals hold together has one value before: a vector's value plane
  with its codes (`meta_of`), and all of a payload enum. `value_groups` in `emit.rs` finds
  them (the enum by the name of its layout, `is_overlay`), `sx.signal.group.{first,count,
  members}` list them, and `keep_values_whole` at the end of a commit (and of the events of
  `sx_settle`) gives those that did not change with the rest their present value as the
  value before. A design without such a value has neither tables nor the pass. A struct
  is not such a value: each field has its own, as a record's in VHDL.
- A wire that a reset runs gives its target the value it starts with, which is then also
  its value before (`Publish::Wired`, not woken).
- Open: an array held as one signal has one old value, the array before the last change
  of any element. NVC keeps one for each part that is written on its own, GHDL (as I
  read the standard) one for each scalar. Siox agrees with NVC for a scalar, a vector
  written whole, a struct and an array of wires.

## 2026-12-26 - Bob: the VHDL mirror suite (`test/vhdl-mirror`)

- The owner: "i want a full suite of similar tests we do with siox written in vhdl, any
  differences can be caught and dealt with". `tests/mirror/NAME.siox` + `NAME.vhd` are
  the pairs, `NAME.txt` what NVC 1.23.1 reports (never written by hand:
  `SIOX_MIRROR_BLESS=1 cargo test --test vhdl_mirror`), `tests/vhdl_mirror.rs` the
  harness. It runs without NVC: Siox is compared with the record, and NVC with the
  record where it is installed.
- 59 files, 519 tests agree. Seven agents wrote them by area; the prefix of a file is
  its area (`waits_`, `signals_`, `clocked_`, `numeric_`, `logic_`, `structure_`,
  `types_`).
- `tests/mirror/open/` holds 85 pairs that differ, or that Siox or NVC refuses; the top
  of each `.siox` says what both report. They are not run. A fix moves its pair (or its
  tests) out of `open/` into the area's file and blesses the record. Rough count: 45
  differ at run time, 36 do not build in Siox, 4 NVC refuses, of which several are
  decisions of the language (no `break`, a range never counts zero times, a released
  driver) and several look like NVC being the lenient one.
- For a twin: a `let` only one process uses is a `variable`; give integers a value on
  both sides (`integer'left`); never let two processes print in one delta cycle (the
  order is open in VHDL); no free-running clock (`clk = not clk after 5ns;` never ends
  in NVC); NVC loads a `process (clk)` register with `clk'event and clk = '1'` at time
  zero when the clock starts high, so use `rising_edge` or start the clock low.
- The owner on the differences (2026-12-26): "What's improvement is what we keep", "Anything
  that breaks the logic compared from vhdl process wise needs to be changed", and on ranges
  "Since we dont have a keyword, it follows the direction of a and b". House rule 10 lists
  what is kept; the 20 pairs for those are in `tests/mirror/decided/` (not run yet). To be
  changed to VHDL: a driver holds its last value; `process { clk = not clk after 5ns; }`
  toggles once (the concurrent statement runs free); a test is a driver (resolved, or an
  error on an unresolved signal); two clocked drivers resolve; an `inout` wire starts from
  its drivers; an `unsigned`/`signed` nothing initialises starts at 'U'; `integer(r)` rounds;
  a slice against the vector's direction and an unconnected input are errors.

## 2026-12-26 - Bob (front): differences of the mirror suite, front end (`fix/mirror-frontend`)

- Working through pairs of `tests/mirror/open/` whose cause is in the lexer, the
  resolver, the checker, std or the emission of writes: attributes of a name that is
  the module's too, `Bit(l)`/`Logic(b)`, real literals with an exponent, a vector
  compared with an integer, `integer(v)` and `rotate_*` with metavalues, negative
  shift counts and delays, a plain write over pending delayed ones. Touches
  `src/resolve.rs`, `src/syntax/lexer.rs`, `src/types`, `src/ir/lower`, `std/logic.siox`,
  `std/bits.siox`, `runtime/process.c`. Another agent has the runtime and IR
  differences in its own worktree.
## 2026-12-26 - Bob (mirror, run-time differences): `fix/mirror-runtime`

- Fixing open pairs of `tests/mirror/open/` that differ at run time: the start value of
  `x::old` of a design input, what is a connection and what an assignment (`src/ir`
  aliases), index and range checks at the statement in a design, a test running only its
  own design, process code of tests with no native lowering, value parameters of
  functions. Touches `src/ir/lower/`, `src/llvm/`, `runtime/process.c` (not its delayed
  writes).

## 2026-12-26 - Jeb: connections compare types; signed and unsigned convert where written

- A block connection is checked by the assignment's rule in the type checker
  (`types/assignments.rs`, `members.rs`), for in, out and inout; elaboration's
  message carries the place and the conversion as help. A struct on a port of its
  own view and an array on a newtype port through `Into` stay legal, and so do
  `Bit`/`Logic` and vectors of them (#651).
- `unsigned` against `signed` is a mismatch everywhere a value is stored (owner,
  2026-12-26). The checker types a concatenation by its parts. std's own
  rereading goes through a private vector type in `std::bits`, so
  `signed<N>(u)` is still free.

Open, for the owner: `ufixed` against `sfixed`, fixed point with no fraction
bits against `unsigned`/`signed`, a user's `#[vector]` type and `[Logic; N]`
against the numeric vectors still assign to one another.
## 2026-12-27 - Bob (mirror, drivers): `fix/mirror-drivers`

- Changing how the drivers of a signal are modelled to VHDL's (LRM 14.7.2/3): a driver holds
  what its process last assigned instead of releasing, an element nothing drives keeps the
  declared value, clocked drivers of a resolved signal resolve, a test is a driver, `inout`
  ports are sources. Touches `src/ir/lower/resolution.rs`, `src/ir/lower/source_processes.rs`
  (the neutral start, test storages), `src/ir/design.rs`, possibly `src/llvm/process/` and the
  pairs `logic_*driver*`, `logic_inout_*`, `structure_test_*`, `waits_two_writers` of
  `tests/mirror/open/`.
- Handoff, same day: done on the branch (not pushed, not merged) in four commits, one per
  cause: held drivers, clocked drivers, a test as a driver (`src/ir/lower/test_drivers.rs`,
  `src/ir/lower/source_processes/drivers.rs`), `inout` ports as sources. Open: a name of a test
  that is a struct or an array of signals, or that is written in part, is not a driver yet,
  and a wire of a test between `inout` ports is still E-P008 (`open/logic_inout_in_test`).
  The suite counts in CHANGELOG.md are not recounted.

## 2026-12-27 - Bob (mirror, small differences): `fix/mirror-small`

- Open pairs with a small cause, one commit each: `process { clk = not clk after 5ns; }`
  toggles once (only the statement outside a process runs free; tests, README and the
  corpus programs `counter_test`, `slice_write_test` now write the concurrent form, the
  corpus on its branch `fix/mirror-small`), `integer(r)` rounds, a slice against the
  vector's direction, an unconnected input, the start value of `unsigned`/`signed`, and
  `mem[addr]` with a metavalue in `addr`. Touches `src/ir/lower/source_processes.rs`,
  `src/testbench.rs`, `src/types`, `std/bits.siox`. The driver model (resolution, held
  drivers, `inout`) is another agent's, in its own worktree.
## 2026-12-30 - Bob: the library tests are one program (`test/linked-suites`)

- The 259 test files that call the compiler as a library moved to `tests/library/`, modules of
  one program instead of 22 MB each (owner's go, 2026-12-30). A branch that adds or changes such
  a file: move it there and add its `mod` line; `every_file_is_listed` fails on one that is
  missing. `checked_units` stays a program of its own. Nothing in `src/` changes.

## 2026-12-30 - Bob: a vector of `Logic` starts at 'U' (`fix/vector-unset-tests`)

- An `unsigned`, a `signed` and a newtype over one that is declared without a value starts at
  all 'U', as in VHDL. This branch adapts the tests, `scripts/check-vcd.py` and the mirror;
  the compiler side (`src/`) is on `fix/vector-unset`. The corpus and siox-paper have a branch
  `fix/vector-unset` each. A register needs a start value or a reset, else it stays unknown.

## 2026-12-30 - Bob: `Assign` replaces `Into` (`feat/assign-trait`)

- Owner's go. `impl Assign<S> for T { static fn assign(value: S) -> T }` in `core::ops` is the
  implicit conversion of a stored value; `From` stays `T(x)`. Touches the checker's site
  conversion (`src/types/operators.rs`, `applications/methods.rs`), its lowering, `core`, `std`
  and the tests; the corpus and siox-paper have a branch `feat/assign-trait` each. A library with
  an `impl Into` turns it round (the error shows how).

## 2026-12-30 - Bob: the mirror runs the pairs that differ (`test/mirror-differences`)

- `tests/vhdl_mirror.rs` runs `open/` and `decided/` as well; their records hold both sides.
  Pairs that both sides refuse are in `refused/`. When a fix makes a pair agree, the suite says
  to move it to `tests/mirror/`. Nothing in `src/` changes.

## 2026-12-30 - Bob: printing a vector shows its unknown elements (`fix/print-unknown`)

- `sx_runtime_format_elements` in `runtime/process.c` gets the elements before the number is
  written, from `emit_format_elements` in `llvm/process/instructions.rs`. `ufixed`, `sfixed` and
  `float` print through their `Display` and still show a number.
## 2026-12-30 - Bob: a split takes its value from the left (`fix/split-order`)

- `assign_parts` (was `assign_signal_parts`) in `ir/lower/source_processes.rs`: elements from the
  leftmost on, for any target. Two tests had the reversed order written down and are corrected.
  Left for after Jeb's batch: an unset `Logic` on a `Bit` port, and a `[Logic; N]` part of a
  concatenation into a vector.

## 2026-12-30 - Bob: a number pattern does not take an unknown vector (`fix/match-unknown`)

- `match_scrutinee_unknown` in `llvm/process/loops.rs` for `match` blocks and values, and
  `known_match` in `ir/lower/source_processes.rs` for functions put in place. On top of
  `fix/print-unknown`.

## 2026-12-30 - Bob: waveforms of whole designs against VHDL (`test/vhdl-waves`)

- `scripts/compare-vhdl.py` compares 15 corpus designs with their twins in `vhdl/` of siox-tests
  (branch `test/vhdl-designs`, which must land first); `scripts/test-corpus.sh` runs it, with the
  records where NVC is not installed. A change to one of those designs needs its twin changed
  too, and `--bless`. Nothing in `src/` changes.

## 2026-12-30 - Jeb: vector families convert only where written

- The storing rule of #1091 covers any two different vector types; an `Assign`
  impl is the written permission and now runs between vector types too.
- std's `bits`, `fixed` and `float` each have a private `Raw([Logic])` with no
  `From`: its constructor rereads the bits.
- `[Logic; N]` against the numeric vectors is unchanged (std's ten `Assign`
  impls); the owner has been asked. A version without them is parked locally.

Open on main: `[Byte; 2]` of a `#[vector]` type "needs their width"; `Gray<4>`
takes no initial value in a design; an unknown `Logic` on a `Bit` port gives an
arbitrary bit; `{ x, y } = c` orders elements differently for signals and
process vectors.

## 2026-12-30 - Bob: `Logic` on a `Bit` port converts (`fix/bit-port`)

- `convert_connection`, `converted` and `elements_differ` in
  `ir/lower/source_processes/wiring.rs`; a test's array on a port of another kind of bit gets
  a net of its own in `ir/lower/collect.rs`, as numbers of another range do. On top of
  `fix/print-unknown`.

## 2026-12-30 - Bob: arrays and number vectors convert only where written (`feat/array-conversion`)

- `[T; N](x)` and `[T](x)` call an `impl From<S> for [T]`: `array_conversion` and
  `check_array_conversion` in `types/calls.rs`, lowered by the recorded conversion
  (`process_converted_value`, which now falls back to a call for a body that loops).
- `families_differ` in `types/operators.rs` is strict: a plain array and a vector family
  differ too. std's ten `Assign` impls are gone. On top of `fix/bit-port`.
- `[T]` followed by `(` must keep parsing as a call on an array of one path.
- With Jeb's batch: a concatenation is a plain array where its array parts are
  (`infer_type_of`), and constant evaluation reads `unsigned(v)` in one (`reread_bits`).

## 2026-12-30 - Bob: literals take the type of their place (`fix/string-literals`)

- `literal_type`, `report_unequal_bits` in `types/operators.rs` and `check_spelled_argument`
  in `types/calls.rs`; a bit pattern matches a plain array of bits, and `Bit` has a `Match`.
  A plain array's literal has its layout in Process IR. On top of `feat/array-conversion`.
- Open: `not "0011"` and an operator between two literals still have no type.

## 2026-12-31 - Jeb: `[value; count]`; arrays as parts of a concatenation

- `Expr::Repeat` is the fill. The parser tells it from the type `[T; N]` by what
  follows: `(` or `::` is the type, and `[T]` before `(` stays a call on an array
  of one path. The value is in the IR once, with a reference per element.
- Array parts of a concatenation join by element, metavalues kept; into an array
  of another type whole elements join.
- A fill is refused for a slice target (`a[0..1] = [f(); 2]`): a slice is written
  element by element, which would call twice.

Open on main: a large array register is slow to build in hardware
(`[unsigned<8>; 4096]` over 35 s, a whole-array copy of `[integer; 1024]` does
not finish in 40 s); `--emit source` prints `[Bit; 4]::length` in the retired
syntax.

## 2026-12-30 - Bob: a seed for each test, waveforms by what changed (`fix/test-seed`)

- `runtime/process.c`: `sx_runtime_run_test` resets `sx_random_state`; every commit of the
  scheduler goes through `sx_publish`, which marks the changed signals of an open waveform.
- `runtime/wave.c`: the tables of the object are turned into a list of entries for each
  signal at the start; a sample visits those of the marked signals.

## 2026-12-30 - Bob: a change wakes 64 processes at a time (`perf/wake-by-word`)

- `runtime/process.c`: `sx_group_waiters` makes (word, bits) of the waiter table at the
  first test; `sx_schedule.plain` has a bit for each process that may be woken. Whoever
  changes `sx_process_state` calls `sx_state_changed`. ABI 28: `sx_process_source_count`.

## 2026-12-30 - Bob: a jointly driven array is committed once (`perf/wiring-once`)

- `src/llvm/emit/wiring.rs`: a signal that several wires write has a place of its own in
  the order, after the last of them (`Place::Commit`). A wire that runs marks it ready in
  place of committing the signal; in the run after a reset each still commits its own.

## 2026-12-30 - Bob: Verilator read and measured for `multiprocess.md` (`docs/parallel-verilator`)

- What it adds to the proposal: processes in fixed clusters by who talks to whom, their
  signals laid out together, a cost in place of a count, a word of progress a thread.
- Its waveform writer on one thread is about ten times ours: taken up next, in `runtime/wave.c`.

## 2026-12-30 - Bob: the waveform writer works on words (`perf/waveform-text`)

- `runtime/wave.c`: a sample takes over the words of an entry once (`sx_wave_take`); the text
  is made of those (`sx_wave_write_digits`), not of the signals. The VCD goes through a
  buffer of 64 kB, and each entry's identifier is made once.

## 2026-12-31 - Bob: a proposal for grouping assignments (`docs/assignment-grouping`)

- `docs/proposals/assignment-grouping.md`: when assignments may run as one block across delta
  cycles without a process being able to tell, what it gains, and in which steps. No code yet.
- HOUSERULES section 10 (owner): a delta cycle no process can observe may go. A debugger
  keeps a step for each assignment.

## 2026-12-31 - Jeb: scans that grew with the design are lookups

- Resolution no longer searches every enum's variants for a one-word name, nor
  all imports for a qualified use; lints for unused imports and parameters count
  uses once; line numbers are found by a table.
- Lowering and the backend look signals, connected ports, entity items, struct
  layouts and calls up by index; the backend's value tables are `FastMap`s.
- A one-line test is as fast as before: half of its 95 ms is the link (28 ms `ld`,
  17 ms `clang` starting). LLVM is now most of a design with many entities used;
  `sx.process.commit.storage` and `sx.process.reset` are over 6,000 lines of IR
  each for 100 entities.

Open: tests/library builds without the std store in 354 places (about 117 s
against 84 s with it).

## 2026-12-31 - Jeb: two bug hunts, first round

- hunt/three-evaluators: generated programs evaluate one expression in up to
  eleven places (constant, test, hardware, called function, -g, bitpack) and
  compare. Causes fixed: `layout_for_type` gave a number the range of another
  declaration; shared functions dropped metavalues; a number beside a vector
  had three meanings. tests/library/one_meaning.rs holds the cases.
- hunt/clean-errors: 861 written programs; internal messages 46 to 3. New:
  src/resolve/orphans.rs (E-P026), tests/wrong_programs_refused.rs,
  tests/orphan_impls.rs.
- Owner, 2026-12-31: a number beside a vector counts in full in `/`, `%` and
  comparisons; orphan rule as Rust, with a new operator word on a library type
  legal; a local function may reuse a library function's name.

Open: `print!("a\0b")` drops the rest (runtime, Bob); `real<0.0..1.0>` ignores
its range; a `match` on `integer<0..3>` covering 0 to 3 is "not exhaustive".

## 2026-12-31 - Jeb: large arrays build in the time of small ones (`perf/array-registers`)

- `src/llvm/wide.rs` runs on the finished module: a value above 1,024 bits is
  copied, compared and put together in memory. Emit wide code as before; the
  pass takes it from there. What it cannot follow stays an integer.
- An element that is a signal of its own (`[integer; N]`) is found by its index:
  a write `m[i] = v` stays one `Assign` whose target is an `Index` of the group
  (`places::staged_element`), where `split_group_index_writes` made a chain of
  tests. The chain is still made for elements of several signals.

## 2026-12-31 - Bob: processes that wake together run together (`perf/clocked-groups`)

- `src/llvm/process/together.rs`: reactive processes of a test with the same sensitivity, that
  can neither fail nor call C, have one entry, that of the first. The rest have activation
  4, as wiring has: the scheduler neither starts nor wakes them. The ABI is unchanged.
- `scripts/test-gdb.sh` steps through two of them.

## 2026-12-31 - Bob: which assignments can run together (`feat/assignment-groups`)

- `src/ir/groups.rs`, `--emit groups`: step 2 of `docs/proposals/assignment-grouping.md`. It
  reads the design and changes nothing; no generated code differs.
- `block_reads` (sensitivity) and `peel` (wiring) are now for all of `src/ir`.

## 2026-12-31 - Bob: groups of assignments run (`perf/assignment-groups`)

- Steps 3 and 4 of `docs/proposals/assignment-grouping.md`. `Design::run_as_one` holds the groups;
  `src/llvm/process/grouped.rs` makes scheduler entries of them (activation 5, numbered after all
  processes), `src/llvm/emit/groups.rs` their code. ABI 29.
- `src/llvm/direct.rs` runs after `wide.rs`: it copies each member and has the copy store where the
  original stages. **A new `sx.process.stage.*` helper needs an `sx.group.store.*`** (`emit_stores`).
- The runtime samples a waveform at the end of a moment only, not between two delta cycles of a
  test that waits for `0ns`.
- `scripts/test-groups.py` compares random designs with groups and with `--no-groups`.

## 2026-12-31 - Jeb: tests of many instances build in the time they need (`perf/many-instances`)

- A test's array whose elements are ports of instances is observed, reset and staged in
  loops (`src/llvm/process/connected.rs`): a pattern of connections that comes more than 32
  times in more than 1,024 bits. Staging then calls `sx.process.stage.*` with a signal id
  known at run time. Other arrays keep their code.
- `u[i].q` of an instance array reads the signals of that instance (`element_signals_value`).
- An element of more than 64 bits is moved in memory (`load_bits`, `store_bits`), never
  shifted into an integer of the whole array: LLVM tries every amount of such a shift.
- In `src/ir`, what was asked of all items or signals for each item or process is a set, a
  table or a sweep. `for_each_written` visits what a place names, without a vector of all signals.
## 2026-12-31 - Bob: the simulation in steps (`feat/steppable-runtime`)

- `sx_runtime_run_test` is a loop over `sx_sim_start`, `sx_sim_settle`, `sx_sim_next_due`,
  `sx_sim_advance` and `sx_sim_finish` (`runtime/process.h`): step 2 of
  `docs/proposals/vpi-vhpi.md`. No behavior and no ABI changes. The state of a run is `sx_run`,
  no longer locals of one function.

## 2026-12-31 - Bob: a Siox block inside a VHDL simulation (`feat/root-ports`)

- `--emit cosim`: steps 3 and 4 of `docs/proposals/vpi-vhpi.md`. `src/cosim.rs` puts the block in a
  generated test and writes the VHDL entity; `src/ir/outside.rs` lists the ports (`Design::outside`).
- `runtime/process.c` has `sx_sim_step`, one delta cycle for a host with delta cycles, and
  `sx_sim_keep_on`. New: `runtime/outside.c` (any host), `runtime/host_vhpi.c`, `runtime/vhpi.h`.
  An object for a host has `sx_deposit` and no groups. Other objects and the ABI are unchanged.

## 2026-12-31 - Bob: a Siox block inside a Verilog simulation (`feat/verilog-cosim`)

- Step 5 of `docs/proposals/vpi-vhpi.md`: `runtime/host_vpi.c`, `runtime/vpi.h` and `verilog_shell` in
  `src/cosim.rs`. One library serves both hosts. `tests/cosim_vhdl.rs` is now `tests/cosim.rs`.
- `W-P014` leaves alone a write to a variable of a process that the next write reads.

## 2026-12-31 - Bob: what a test declares is a signal (`feat/test-lets-are-signals`)

- The owner's decision: a `let` outside the processes of a test is always a signal, also where one
  process alone uses it. `signal_storages` no longer counts users and `own_variables` is gone.
  `ProcessStorage::is_variable` says what is left: a `static let`, a `Vec`, a `String`.
- For a twin: a `variable` of the VHDL is a `let` inside the Siox process, a `signal` one outside it.
- Needs siox-tests `feat/test-lets-are-signals`, which waits (`await 0ns;`) where a test reads back.

## 2026-12-31 - Bob: a slice keeps its labels (`feat/slices-keep-their-range`)

- The owner's decision: the range changes only where a new one is assigned. `arr[1..3][k]` is `arr[k]`;
  `flatten_slice_chains` rewrites it so and records the labels a run-time index may name
  (`Typed::slice_labels`). `packed_slices` and the renumbering are gone.
- `ranges::relabelled` gives an argument the labels its parameter declares, `[T; N]` too. A parameter
  without a range takes those of the argument.
- A runtime array has labels (`sx_runtime_string.left`, `.descending`): new host calls
  `sx_runtime_array_relabel` and `sx_runtime_array_bound`. Loops over one stay positional.
  ABI 30.
- `same_known_type` no longer compares the lowest label of arrays: two parts of one are of one type.
  For a vector family it does, as the labels of a `ufixed` are its format.

## 2026-12-31 - Bob: tools drive a Siox design through VPI (`feat/vpi-server`)

- Step 6 of `docs/proposals/vpi-vhpi.md`. `--emit sim` builds an executable of one block without a
  test, which loads a VPI library (`--vpi LIB`) such as cocotb's. New: `runtime/serve.c` (the block's
  objects, puts, forces and the loop, for any interface), `runtime/serve_vpi.c` (VPI), and
  `src/llvm/process/objects.rs`, which writes the tables of the objects.
- `sx_sim_step` in `runtime/process.c` is now `sx_sim_publish` and `sx_sim_run`; it does the same.
  Test executables and hosted blocks are linked as before, and the ABI is unchanged.

## 2026-12-31 - Bob: a write that cannot be done ends the run (`feat/vpi-range-errors`)

- `sx_serve_refuse` in `runtime/serve.c`: a put of a value the type does not have, or a force of what
  a connection computes, fails the run. cocotb does not ask for the error of a write.
- For the VHPI server too: call it wherever a put returns an error.

## 2026-12-31 - Jeb: a debugger is copied only what changed (`perf/debug-refresh`)

- `sx.debug.refresh` is still called at every source boundary, but makes only the copies that are
  due (`src/llvm/process/debug/refresh.rs`). `sx.debug.mark(signal)` makes those of a signal due.
- **Code that writes `cur` must call `show_signal` (`emit.rs`)**, or a debugger shows the old value.
  A debug assertion finds a function that writes `cur` and marks nothing. Stores to test storages
  and process locals are found in the finished module, and need nothing.
- Strings are still copied at each boundary. No runtime or ABI change.
## 2026-12-31 - Bob: tools drive a Siox design through VHPI (`feat/vhpi-server`)

- Step 7 of `docs/proposals/vpi-vhpi.md`. Working in `runtime/serve.c`, the new `runtime/serve_vhpi.c`,
  `runtime/vhpi.h`, `runtime/process.c` (`sx_sim_run` only), `src/llvm/process/objects.rs`,
  `src/cosim.rs` and `src/driver/build.rs`.
- `sx_serve_by_cycle` in `runtime/serve.c` gives the loop VHDL's delta cycles; VPI runs as before.
  Objects are now listed as they are declared, for VPI too.

## 2026-12-31 - Bob: `docs/proposals/vpi-vhpi.md` is built, and gone

- How co-simulation, VPI and VHPI work is in siox-paper, `docs/co-simulation.md`. What is left is on the
  board: "Co-simulation: what a Siox block ... cannot do yet" and "VPI, VHPI and cocotb: leftovers".

## 2026-12-31 - Bob: an `inout` port on a part of a signal (`fix/inout-on-an-element`)

- In `src/ir/lower` only: the new `inouts.rs`, and `body.rs`, `collect.rs`, `resolution.rs`,
  `test_drivers.rs`; `redirect` in `src/ir/item_facts.rs`. Such a port has a second signal,
  `NAME$drive`, for what it drives; the items that write the port write that (`contributions`).
- In a test each `inout` port is an input and an output. Not merged before Jeb's two branches.

## 2026-12-31 - Jeb: a write to a test's array stages what it writes (`perf/staged-inputs`)

- `stage_rows` and `stage_storage_value` take what is `Written`: a constant place picks its rows as
  the test is built, one found as the test runs has a table of the rows for each place
  (`connected::touched`), in the order of the connections, so that the first number out of range is
  still the one reported. A storage with an `inout` connection stages all, as before.
- `src/llvm/lanes.rs` runs on the finished module, after `wide.rs`: LLVM 23.1's InstCombine reads the
  wrong word of a vector of 3, 5, 6, 10 or 12 words that an element was put in. **Build a vector of a
  value's words with `insertelement` and an integer cast of it, as `from_lanes` does; the pass sees no
  other form.**
- LLVM misreads such a vector only where it finds the place itself and the compiler had not (a signal
  that keeps its first value), so a test with a place known only at run time cannot show the fault:
  `tests/lanes_of_a_written_array.rs` has both, and looks for the shape in the IR. `set_wide_word`
  has the form too, and the pass changes it.

## 2027-01-01 - Bob: enum ports of a block in another simulator (`feat/cosim-enum-ports`)

- `src/cosim.rs`, `src/ir/outside.rs`, `emit_outside_ports` in `src/llvm/process/metadata.rs`,
  `runtime/outside.*` and `runtime/host_*.c`. In VHDL an enum is a type of a package beside the
  entity, in Verilog the numbers of the source, not the stored codes.

## 2027-01-01 - Bob: several instances of a block in another simulator (`feat/cosim-instances`)

- The state of a design is global data of its library. Each instance after the first loads a copy of
  the library from memory (`sx_outside_another` in `runtime/outside.c`) and is that copy, with its own
  callbacks. `runtime/outside.*`, `runtime/host_*.c`, `runtime/vpi.h`; the simulation runtime is as it was.

## 2027-01-01 - Bob: a generic entity as the top of a co-simulation (`feat/cosim-generics`)

- `src/cosim.rs` takes the arguments of a generic entity from `--top "Fifo<8, 16>"` and fills them in
  the types of the ports of the generated test. `--emit object` takes a name only, as before.
- On top of `feat/cosim-instances`.

## 2027-01-01 - Bob: the numbers of an enum through VPI (`fix/vpi-enum-numbers`)

- `sx_object_symbols` has `Name=code:number` for an enum: `runtime/serve*.c` and
  `src/llvm/process/objects.rs`. VPI gives the number, VHPI the place, as before.

## 2027-01-01 - Jeb: arrays of one-symbol elements build in time (`perf/bit-inputs`)

- An element of a packed vector is connected by a process with a literal index, where an element of an
  array of `unsigned<8>` in a test is bound to the port. `give_indices` in
  `src/llvm/process/shared.rs` has 128 processes or more that differ in such an index share a body:
  the index becomes `ProcessValueKind::Given`, which only the emitter makes. **A `match` on
  `Number` in the backend needs an arm for `Given`.**
- A connection that reads a storage of a test is woken by the change that the commit of the storages
  records (`sx.wiring.stored` in `src/llvm/emit/wiring.rs`), and by a declaration that gives the storage its
  first value, which is no change (`publish_storage`). It ran in every commit, and still does
  where another simulator holds the design, or the storage has no state to compare.
- Connections that wait for the same run as one place, up to 64, in a loop: `run_together` with a
  table of entries for the commit alone. Not with `-g`.
- `masked_words` (`src/llvm/mod.rs`): one word is staged of any signal above 128 bits.
  `current_value` reads a wide signal in place. `words::Joined` puts parts into a value in registers.
- `scripts/bench/many_ports.py OLD NEW` compares the time per cycle of two compilers.
- Not done: thousands of signals declared one by one, all written by one process. That process is one
  block for LLVM, which takes the square of its length: 4,000 inputs 7.6 s for `Bit`, 19 s for
  `unsigned<8>`.
## 2027-01-01 - Jeb: instances of a generate are connected after their declaration (`fix/instance-in-for`)

- `assigns_block_locals` (`src/ir/lower/body.rs`) took `let e: Sub; e.a = x;` in a generate for a
  write of a block local, so the generate was lowered as one item without the names of its instances.
  An instance is no local now, and the paths that connect by declaration do the rest.
- `post_decl_driven` (`src/elab.rs`) looks for connections by the name in the source, in the block
  that declares the instance; it compared that name with the built one (`e_0`), hence the W-P012.
- `signal_names` (`src/syntax/generate.rs`): a `let` of a generate that a port is connected to after
  the declaration is a signal, as one in the declaration is.
- A test whose statements outside a process run in order has what such a generate builds in
  `Design::test_generates`.
- The rule that an `inout` port is not connected by assignment (#191) is in `port_connection`, which
  every form goes through. `reject_second_drivers` counts the connections of the declarations.
## 2027-01-01 - Jeb: two drivers of a test's port (`fix/connection-rules`)

- `drive_test_ports` (`src/ir/lower/test_ports.rs`) finds what assigns each input port of a test's
  instances: processes, connections, names bound to the port. Where two sources share a part, each
  process and ordered connection gets a signal of its own, `PORT$sourceN`, connected to the port; the
  rules for entities (`report_conflicts`, `resolve_writers`) then report or resolve them. A port with one
  source is lowered as before.
- `TestDriver` has the `net` its driver is of, and `TestWriter::Connection` is a statement outside a
  process. The drivers are found by name until the items are lowered (`port_drivers`), and hidden then.
- A process that assigns an element with an index known only when it runs drives the whole vector, as in VHDL.
  A loop with constant bounds drives the elements it assigns, as in an entity.
- `signal_layout` in the backend knew the layout of a lone signal by its path only if that was in
  the names of the design; contributions are not. A number assigned to a contribution of a `unsigned` left
  its codes at `'U'`, also for an `inout` port connected to an element of an array (`p = 5;` gave `XUXU`).
- Not changed: a signal may be used above its `let` outside processes, in an entity and in a test, and so may
  an instance.
## 2027-01-01 - Jeb: declared above the first use (`feat/declare-before-use`)

- `ConnectedPorts` (`src/ir/lower/source_processes.rs`) listed a connection under the first part of its path,
  the label for a signal of a labelled block, where `testbench_bindings` looks for `b.s`.
- The rule is in `src/syntax/locals.rs`, the pass that has the scopes of every body, before blocks and
  generates are rewritten: a `let` outside processes is a variable there with `is_signal`, which no
  lint and no renaming is about. It reports E-P001 itself for signals. For a process's variables the
  checker does, and `DiagnosticSink::expect_unknown` gives that error its label and fix.
- `macros::expand_logged` takes the `SourceMap`, for the text that the fix moves.
- An attribute bound above the `let` of what it is on is an error in a commit of its own, the last of the
  branch. Ports, entities and a signal of another `impl` can be named anywhere.
- Attributes bound above the `let` of what they are on (`attr k for s = 1; let s: ...`) are no error in this step.

## 2027-01-02 - Bob: a test's process without `await` follows what it reads (`feat/test-process-follows-reads`)

- By the owner: as VHDL. `follow_reads` (`src/ir/lower/source_processes.rs`) makes such a process
  `Reactive` with the sensitivity of `sensitivity::of_blocks`; one that suspends, or reads nothing, stays
  `TimeZero`. It is lowered as a process of a test before that, so its matches still warn of a metavalue.
- A reactive process does not keep a test going, as a connection does not.

## 2027-01-02 - Bob: a process of a test drives the parts it assigns (`fix/test-part-drivers`)

- `drive_test_names` left a vector that a process assigns in part as storage, where the last write won. It is a
  net now where two sources share a part, or a part of it is on an `inout` port: each process has its
  driver, connected for the parts it assigns only (`connect_driven`), as `drive_test_ports` does for ports.
- `Written.parts` has the processes that assign a part; `apart` is left for names a method assigns.
  `test_name_writes` gives the places, by the walk of `Writes`, which takes the names it is asked for.
- The parts on ports are connected after this (`connect_test_parts`), to the net where there is one. An
  `inout` port on a part is no error (E-P008) any more beside a process that assigns another part, or the same.
- The drivers are hidden after the items are lowered (`port_drivers`): their connections name them.
- Not here: a struct or an array of several signals, where two processes still write one storage.

## 2027-01-02 - Bob: and those of structs and arrays (`fix/test-struct-drivers`)

- `drive_test_names` makes each signal of a name a net (`seed_test_signals`, `testbench_nets` by the path of
  each), and gives a process a driver, `NAME$sourceN` and what follows in the path, for those signals only
  that it assigns something of (`places_in`). `$driverN` is the name of contributions, which collided.
- `signal_reference` takes such a name as its signals, as in an entity, where it is a net of processes.
- `test_name_writes` cuts a place at the first index known only when it runs: a driver of all before it.
- A vector without a start value began at `'0'` in place of `'U'` where it is such a net (since #1144): `seed_default`.
- `tests/mirror/port_drivers` is Jeb's, recorded with NVC 1.23.1.
- Processes that share no part share one driver signal (`disjoint`): a signal each was quadratic for a generate.
## 2027-01-02 - Jeb: an item above its use (`feat/items-in-order`)

- `src/syntax/order.rs` has the rule. `src/syntax/locals.rs` gives it each path that no local answers to,
  after macros are expanded; it compares the places of the two items in the module, so what a macro makes
  stands where it was called. A macro's own place is checked in `Expander`, where its declaration still is.
- One constant, `USE_ABOVE`, decides between an error and a warning.
- `take_forward` pairs forward declarations with their bodies and removes them: no later pass sees one.
- Not checked: operators, and methods of another `impl` block, which depend on types.
- `--emit expanded` prints items in order (`locals::in_order`), with forward declarations where they are
  needed: passes put the types they make at the end of a module, and its output has to compile.
- `std::fixed`, `std::float`, `std::bits`, `std::alloc::string` and `core::attrs` are the same lines in
  another order, with helpers first.
