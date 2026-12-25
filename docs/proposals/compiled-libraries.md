# Compiled libraries

Status: **in progress** (owner, 2026-12-24). Steps 1 to 4 are implemented: `sioxc`
writes a compiled library and builds with it, and Wafer (step 6) compiles each
dependency once. The logic tables of `std` are stored too (step 5). The language
server reads both. Machine code (step 7) and protected libraries are left.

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

Those have landed. Measured with step 4, whole builds, medians of 11 runs, in
milliseconds:

| Program | library as source | compiled library |
| --- | --: | --: |
| one-line test | 52 | |
| 400 entities, 1 used | 90 | 83 |
| 400 entities, all used | 1,106 | 1,092 |

What a compiled library saves now is small, 7 to 14 ms, because the frontend became
fast. The larger parts left were checking `core` and `std` in every build, which is no
longer done (see step 4), and are machine code (step 7).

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

**One exact compiler.** The tree changes several times a month, so an ordinary file from
any other compiler build is refused with a message that says to rebuild. rustc
does the same. Wafer does that rebuild.

**Trust.** A damaged or cut file gives an error, never a crash or wrong hardware.
The hashes find accidents; they do not prove who made a file.

## Protected libraries (later)

Not being worked on (owner, 2026-12-24): written down so that the steps before it
leave room. Only the layout of the file takes it into account now.

The second goal (owner, 2026-12-24): a vendor can give a library to a customer
who can simulate with it, but cannot read the design. What is left to the
customer is what a black box allows: drive the ports and watch them.

Scrambling or encrypting the bodies would not do. The customer's compiler has to
undo it to use them, so the key is in the customer's hands. A protected library
therefore leaves the bodies out:

| | Ordinary library | Protected library |
| --- | --- | --- |
| Public declarations: ports, types, constants, documentation | yes | yes |
| Bodies as checked trees, and their facts | yes | no |
| Source text | yes | no |
| Private names, file paths, line numbers | yes | no; internal symbols are numbers |
| Machine code | step 7 | required |
| Generic entities and functions | specialized by the user of the library | only for the parameter values the vendor compiled; another value is an error that lists them |
| Waveforms and debugger | everything | ports only |
| A failing check inside | names the line | names the entity and a number the vendor can look up in a file kept from the build |

What it does not promise:

- Machine code can be disassembled. It takes far more work than reading a tree and
  gives no names or structure of the source back, but it is not impossible, and
  constant tables are in the file as data.
- Values can be read from the memory of a running simulation.
- It is a simulation model. A customer who builds hardware with it needs a netlist
  or the encrypted source that FPGA and ASIC tools accept (IEEE 1735); that belongs
  to `rtl-interface.md`.

Encryption comes on top of leaving the bodies out, not instead of it. The code
section can be encrypted apart from the public declarations. That protects a file
that is copied or leaked. It does not stop a customer who holds the key: a processor
runs plain code, so on the customer's own computer it is in memory somewhere.

Ideas to choose from when this is taken up:

- machine code made harder to follow;
- a key per customer, never one built into the compiler or the runtime, where
  everybody has it; a licence check, and a watermark that shows whose copy leaked;
- a protected block as a program of its own behind one small interface (port values
  in, port values and the time of the next event out), so that the vendor chooses
  where it runs:

| Host | Who can read the code | Cost |
| --- | --- | --- |
| Linked into the simulator | an expert with a disassembler | none |
| A separate program (sandbox) | an expert who reads its memory | an exchange per activation; it can be denied files and network, which protects the customer as well |
| A secure area of the processor (SGX, TDX, SEV) | not the customer in normal use; some have been broken | needs the hardware, mostly servers |
| The vendor's server | the vendor | slow, and needs a connection |

To measure first: what an exchange costs beside the roughly 300 ns a clock cycle of
one counter takes today.

`--emit` writes a protected library only when asked, with an option of its own,
and refuses, with the names, what cannot be protected: a public function or
constant whose value the customer's compiler needs, an exported macro, or a
generic entity without a list of parameter values.

The interface of a compiled entity must not depend on what is inside, or the inside
shows and every change breaks its users: each port has one fixed layout, metavalues
included, and the entity states which inputs its outputs follow without a clock.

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

- `--crate-name NAME` and a disambiguator (`-C metadata=`) name the unit. The root
  module has the crate name too, whatever its file declares: a program with two
  versions of a library has two modules.
- `--emit metadata` writes the compiled library, and `--emit object,metadata` writes it
  beside the object.
- `--extern NAME=PATH` gives a compiled library. The name is how this build calls
  it; its declarations keep their own identity.
- `-L dependency=DIR` is where libraries of libraries are, found by identity and
  hash, not by file name.

`--module NAME=PATH` stays, for libraries given as source.

## Steps

Each is its own pull request, with the corpus green in both configurations.

1. **No consumer in a library.** Operator words, derives and pooled names are
   looked up where they are visible. *Accepted when* a library's tables are equal
   under two consumers, one of which declares the same words. **Done.**
2. **Library facts apart from instantiation facts.** **Done.** What checking a generic body
   says by itself is one table; what an instantiation adds is another, made by the
   build that instantiates. *Accepted when* step 1's test holds with generics.
3. **The format.** A writer and a reader for the trees and the tables, listed in
   one place by a macro, about a line per field, without a new crate. *Accepted
   when* every module of the corpus, core and std comes back equal, and any cut or
   changed byte gives an error or an equal value, never a crash. **Done:** 308
   programs of the corpus come back with the same IR, LLVM text and diagnostics.
   Reading and adding to a session takes 1.0 ms where the frontend takes 11 (a
   one-line test, with core and std), and 4.7 ms where it takes 107 (a generated
   library of 400 entities).
4. **Loading.** `--emit metadata`, `--extern`, `-L dependency`, and stages that
   take imported modules as done. *Accepted when* a consumer builds after the
   library's source files are deleted, no library file is read, and output and
   waveforms are the source build's. **Done.** The frontend checks a program in
   units that add to one session: `core` and `std`, then each library, then the
   program. A library holds its modules as they were checked, before the passes that
   rewrite bodies, and an outline of them as they were parsed for the passes before
   resolution. Every program of siox-tests is the same when its `std` is checked
   apart, and when it is a compiled library that another program runs. Left open:
   - a file that a library's hardware is initialized with (`let rom: T =
     read<T>("rom.bin");`) is read by each build that uses the entity, from beside
     the library's source, until step 5;
   - crates given as source (`--module`) become part of the library, so two libraries
     cannot each be compiled with the source of a third; one that is given an identity
     of its own (`ModuleSource::with_crate_identity`) is a dependency without a file,
     and the library cannot be used yet;
   - a name for a library other than its own (`--extern NAME=`) is one segment.
   **`core` and `std`** are stored the same way, by the first build that needs them
   (`src/compiler/standard.rs`): a file for each combination of their modules that
   programs take, 11 for the 363 programs of siox-tests, in the user's cache directory.
   The name is a hash of the compiler build, the target, and the text and path of
   `std`, so nothing has to be kept up to date. A one-line test builds in 42 ms where
   it took 53, and is checked in 12 where it took 22; the program above that uses 1 of
   400 compiled entities builds in 69 ms where it took 83. This is the one place that
   `sioxc` chooses itself (rule 5); `SIOX_CACHE_DIR` sets it, and empty is off. A
   program that embeds the compiler has none unless it names one.
5. **Stored constants and logic tables.** *Accepted when* results are equal and
   the one-line test is measurably faster. **Done** for logic tables: what was computed
   between checking and the IR took 4.0 ms, of which the tables of `std`'s logic types
   3.3 and all other constants less than 0.1. They are kept in a file beside the stored
   `std` (`src/ir/logic_tables.rs`), and used if every operator of the type is in `std`.
   A one-line test builds in 38 ms where it took 42, and a check takes 13 where it took
   16. Other constants are not stored: there is little to gain.
6. **Wafer and the language server.** *Accepted when* a change to one library
   rebuilds exactly what depends on it. **Wafer is done**, on its branch
   `feat/compiled-libraries`: a library unit writes its `.smeta` file, and an object only
   when the library itself is asked for; its users get `--extern` and `-L dependency=`.
   Cargo's fingerprints decide what is out of date. Two packages with one library name
   get crate names with their versions. A library whose tests use a package that depends
   on the library itself cannot be built, as before. **The language server** knew no
   dependencies at all. Its branch `feat/compiled-libraries` reads compiled
   libraries and the stored `std`, so an edit takes 9 ms where it took 22. What each
   package uses it finds in `target/siox-packages.json`, which Wafer writes in every
   build, or in the client's options. It is built without LLVM, so a compiler's build number has only its
   sources, and a library names its target as rustc does.
7. **Machine code.** Symbols that name crate and specialization; the code of an
   entity apart from the storage of each instance; registration of an instance's
   processes, signals and waves with the runtime. *Accepted when* two instances of
   one compiled entity run independently, the object file is reused and not made
   again, and a library without machine code gives a clear error where code is
   required. This changes the contract with the runtime and may cost speed, since
   LLVM no longer sees both sides; it gets its own design first. Protected
   libraries need it as well.
8. **Protected libraries**, later. *Accepted when* a consumer simulates with the library's
   sources gone and gets the source build's output and port waveforms, with two
   instances and in both configurations; and a search of the file finds no private
   name, path, message or line of source, which a test does with marked names.

## Decisions

The first is the owner's. The others are taken as suggested in the plan until the
owner says otherwise.

| Question | Answer used |
| --- | --- |
| Is the goal build speed, or shipping a library without its source? | Both (owner, 2026-12-24): speed, and libraries a customer can use but not read. An ordinary library hides nothing; a protected one holds no bodies. |
| May bodies be stored as checked syntax trees? | Yes, no second tree. |
| Must a file survive a compiler update? | An ordinary one no, it is rebuilt. A protected one cannot be rebuilt by the customer: either the vendor ships one per compiler release, or its small interface part and the runtime contract get a version that outlives releases. To decide when step 8 is taken up. |
| Where is a custom operator's word reserved? | Only where it is visible (owner, 2026-11-27). |
| Are core and std compiled ahead too? | Yes, once, by the first build that needs them (owner, 2026-12-25: "compile it once and then reuse"). |
| Is source text in the file, for messages? | Yes, except in a protected one. |
