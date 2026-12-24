# Compiled libraries

Status: **in progress** (owner, 2026-12-24). It replaces section 6 of
`compiler-foundations.md` and the plan in siox-paper's
`docs/rustc-compiled-units` branch of October. No step has landed yet.

A library is compiled once. A build that uses it reads the result, and does not
read, expand, resolve or check the library's source again. Rust does this with
`.rlib` and `.rmeta` files, and the roles here are Rust's; the bytes and the
file names are our own.

Not to be confused with codegen units (#942), which split one program so that
LLVM works on its parts at the same time. Those keep nothing for the next build.

## What it saves

Measured on 37d9dcfc, release build, medians of 3 to 7 runs, in milliseconds.
The library is generated: 400 distinct entities of 30 lines.

| Program | parse | expand | resolve | check | lower | LLVM | link | total |
| --- | --: | --: | --: | --: | --: | --: | --: | --: |
| one-line test | 7 | 5 | 5 | 17 | 50 | 12 | 49 | 146 |
| 400 entities, 1 used | 39 | 1,084 | 66 | 472 | 56 | 35 | 51 | 1,806 |
| 400 entities, all used | 51 | 1,119 | 98 | 557 | 1,625 | 12,020 | 120 | 15,604 |

The most each stage of this proposal can save, before the cost of loading:

| Program | No parse, expand, resolve | No check of bodies, stored constants | Reused machine code |
| --- | --: | --: | --: |
| one-line test | 17 (12%) | 66 (45%) | 0 |
| 400 entities, 1 used | 1,189 (66%) | 521 (29%) | 0 |
| 400 entities, all used | 1,189 (8%) | 521 (3%) | 13,600 (87%) |

Part of this is plain slowness that is being fixed on its own: logic truth
tables computed again in every build, import rewriting that is quadratic in a
module's items, and checker tables copied for every generic instantiation. The
tables are measured again when those land, and what remains is the measure this
work is judged by.

## What a compiled library holds

After checking, a build has four things, and every later stage works from them:
the modules' syntax trees, expanded and rewritten; the sources, for messages;
`Resolved`, what each name means; and `Typed`, what each expression is. A
compiled library is those four for the library's own modules, and a header.

| Part | Why it is needed |
| --- | --- |
| Header | format, compiler build, target, `--cfg` options, crate name and disambiguator, a hash of each dependency |
| Declarations | types, traits, impls, signatures, visibility, lang roles |
| Bodies | functions, entities and processes, as checked trees: a generic body is specialized in the build that uses it, and a design is elaborated there |
| Facts | the definitions and types the trees refer to |
| Macros and written forms | what the stages before resolution need of a library: exported macros, sum types, derives, operator words |
| Sources | so that an error in library code still shows its line |
| Constants and logic tables | results that do not depend on the consumer |
| Machine code | later, step 7 |

Bodies are stored as checked syntax trees, with the tables that explain them. The
`.sioxlib` experiment that was removed stored parsed trees and then resolved and
checked them again; this does neither. A separate tree for resolved code would be
a second representation of every construct, and section 4 of the foundations
decided against one.

**Numbers are local.** A `DefId`, a file number and an expansion number mean
something in one build only. Inside a file they count from zero; the loader adds
the consumer's offsets. A reference to another library is by `PersistentDefId`
(crate, version, module and name) and is looked up, never guessed.

**One exact compiler.** The tree changes several times a month, so a file from
any other compiler build is refused with a message that says to rebuild. rustc
does the same. Wafer does that rebuild.

**Trust.** A damaged or cut file gives an error, never a crash or wrong hardware.
The hashes find accidents; they do not prove who made a file.

## Rules

1. **A library means the same whoever uses it.** Its stored facts must be equal
   when it is compiled for two different consumers. Today they are not: custom
   operator words, derives and some tables pool names of all modules, and the
   types of a generic body are merged over the instantiations in the program.
2. **One pipeline.** An imported library enters the same stages as local source,
   already done. There is no second frontend and no other simulator.
3. **Same result.** Output, waveforms and messages are those of a source build.
   The whole corpus runs both ways, because a table that was forgotten would
   otherwise give wrong hardware silently.
4. **Checks of the whole design stay in the build that has the whole design:**
   connections, directions, drivers, resolution, coherence of impls.
5. **The compiler finds no packages.** Wafer decides what to build, in what order
   and where files are. `sioxc` is told every path.

## Command line

As rustc's, where the meaning is the same:

- `--crate-name NAME` and a disambiguator (`-C metadata=`) name the unit.
- `--emit metadata` writes the compiled library; today it writes a stamp that
  only says that the check passed.
- `--extern NAME=PATH` gives a compiled library. The name is how this build calls
  it; its declarations keep their own identity.
- `-L dependency=DIR` is where libraries of libraries are, found by identity and
  hash, not by file name.

`--module NAME=PATH` stays, for libraries given as source.

## Steps

Each is its own pull request, with the corpus green in both configurations.

1. **No consumer in a library.** Operator words, derives and pooled names are
   looked up where they are visible. *Accepted when* a library's tables are equal
   under two consumers, one of which declares the same words. In progress:
   `fix/library-independence`.
2. **Library facts apart from instantiation facts.** What checking a generic body
   says by itself is one table; what an instantiation adds is another, made by the
   build that instantiates. *Accepted when* step 1's test holds with generics.
3. **The format.** A writer and a reader for the trees and the tables, listed in
   one place by a macro, about a line per field, without a new crate. *Accepted
   when* every module of the corpus, core and std comes back equal, and any cut or
   changed byte gives an error or an equal value, never a crash.
4. **Loading.** `--emit metadata`, `--extern`, `-L dependency`, and stages that
   take imported modules as done. *Accepted when* a consumer builds after the
   library's source files are deleted, no library file is read, and output and
   waveforms are the source build's.
5. **Stored constants and logic tables.** *Accepted when* results are equal and
   the one-line test is measurably faster.
6. **Wafer and the language server.** *Accepted when* a change to one library
   rebuilds exactly what depends on it.
7. **Machine code.** Symbols that name crate and specialization; the code of an
   entity apart from the storage of each instance; registration of an instance's
   processes, signals and waves with the runtime. *Accepted when* two instances of
   one compiled entity run independently, the object file is reused and not made
   again, and a library without machine code gives a clear error where code is
   required. This changes the contract with the runtime and may cost speed, since
   LLVM no longer sees both sides; it gets its own design first, after steps 1 to
   4 are measured.

## Decisions

Taken as suggested in the plan until the owner says otherwise.

| Question | Answer used |
| --- | --- |
| Is the goal build speed, or shipping a library without its source? | Speed. The file holds bodies, so it hides nothing. |
| May bodies be stored as checked syntax trees? | Yes, no second tree. |
| Must a file survive a compiler update? | No, it is rebuilt. |
| Where is a custom operator's word reserved? | Only where it is visible (owner, 2026-11-27). |
| Are core and std compiled ahead too? | Later, once a user library works. |
| Is source text in the file, for messages? | Yes. |
