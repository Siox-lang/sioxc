# Compiled libraries: plan for compiler-foundations section 6

Measured on origin/main 37d9dcfc, release build, under the shared lock; medians of 3 to 7 runs. Large designs are generated: N distinct 30-line entities in a library passed with `--module`.

## 1. What it would save

Milliseconds per phase. Process start and exit add about 20 ms.

| Program | parse | expand | resolve | check | lower | LLVM | link | total |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| one-line test | 7 | 5 | 5 | 17 | 50 | 12 | 49 | 146 |
| riscv_alu_test (89 lines) | 7 | 5 | 5 | 16 | 52 | 61 | 46 | 194 |
| float_conformance_test (413 lines) | 17 | 20 | 11 | 74 | 746 | 828 | 50 | 1,746 |
| 400-entity library, 1 used | 39 | 1,084 | 66 | 472 | 56 | 35 | 51 | 1,806 |
| 400-entity library, all used | 51 | 1,119 | 98 | 557 | 1,625 | 12,020 | 120 | 15,604 |

Core and std are nearly all of the one-line test's 34 ms frontend: an empty module costs 32 ms.

The most each step could save, before the cost of loading the artifact. (Just copying the syntax tree in memory takes 1 to 10 ms; decoding costs more.)

| Program | Step 2: no parse, expand, resolve | Step 3: no body checks, stored constant tables | Step 4: reused native code |
|---|--:|--:|--:|
| one-line test | 17 (12%) | 66 (45%) | 0 |
| riscv_alu_test | 17 (9%) | 65 (33%) | 0 |
| 400 entities, 1 used | 1,189 (66%) | 521 (29%) | 0 |
| 400 entities, all used | 1,189 (8%) | 521 (3%) | 13,600 (87%), test code included |

Three hot spots make up much of steps 2 and 3, and can be fixed without artifacts:

- **Logic truth tables, 49 ms in every build.** Timed in `lower_hardware`'s enum setup; from reading, it is `compute_logic_encodings` (`ir/lower/metavalue.rs`), which evaluates std's operators about 600 times.
- **Import rewriting is quadratic:** 1,068 ms at 400 entities, 66 ms at 100. Likely cause: `Rewriter` (`syntax/imports.rs`) clones the module's name table per function and block.
- **The checker copies its tables per generic instantiation** (`check_instantiation`, `check_entity_instantiation`). The same std modules take 15 ms to check in a small program, 76 ms beside 400 entities.

## 2. What stands in the way

**Later stages read dependency syntax trees**

| Consumer | What it takes |
|---|---|
| `DeclarationIndex::collect`, `insert_item` (`resolve/declarations.rs`) | borrows every declaration; rebuilt in the resolver, checker, elaborator and lowering |
| `Checker::collect`, `check_instantiation`, `check_entity_instantiation` (`types/collect.rs`, `assignments.rs`, `impls.rs`) | signatures; generic bodies, checked again per instantiation |
| `consteval::Source` (`types/consteval/source.rs`), `EnumValues::refine` | constants, function bodies, enum values |
| `Elaborator::collect`, `build` (`elab.rs`) | entity and impl bodies |
| `testbench::discover`, `implementation_items` (`testbench.rs`) | attributes, entity bodies |
| `process_functions`, `Procedures::new`, `constant_suffixes`, `inline_call_once`, `inline_process_procedure_call`, `lower_items` (`ir/lower/source_processes*`) | function, operator, conversion and process bodies |
| `Lowering::collect`, `lower_entity`, `lower_body`, `fold_module_constants`, `array_families` (`ir/lower/`, `ir/lower_helpers/types.rs`) | impls, constants, struct layouts |
| `macros::expand_logged`, `sum::lower`, `methods::entity_methods`, `assoc::substitute`, `struct_defaults`, `impl_aliases` (`syntax/`) | macro bodies, and declarations as written before lowering |

**A dependency's result depends on its consumer**, so it cannot yet be compiled once:

- Custom operators from all files form one table (`discover_dependencies`). Confirmed: a test declaring operator `nxor` makes a library with a parameter `nxor` fail to parse.
- `macros::derive`, `hardware_statics` (`parameter_writers`), `builtin_paths` and the resolver's `associated_fns` pool names across modules by leaf name.
- `keep_instantiation_types` merges the types of a generic body over every instantiation in the program and drops conflicts.

**Tables use session numbers.** `Resolved` and `Typed` are keyed by `Span` and `DefId`; spans hold a file number and an expansion number. `PersistentDefId` and `PersistentTy` exist, but only tests use the import side, and the CLI cannot set a crate identity.

**Native code belongs to one design.** Signal tables, metavalue companions, multi-driver resolution and call choice are decided for the whole design, and functions have internal linkage.

**Wafer** passes every transitive library as source (`--module`, `--module-cfg`), so each dependent processes them again. It also compiles each library to an object or check stamp that no dependent reads. It needs `--crate-name` with a disambiguator, `--extern`, `-L dependency=`, a real metadata file, and its name in `--print file-names`.

## 3. Options

### (a) Full design of section 6

| PR | Size | Accepted when | User gets |
|---|---|---|---|
| A1. Remove the consumer leaks | 6 files, 300–500 lines | a library's tables are equal under two different consumers | the operator bug above fixed |
| A2. Keep library facts apart from instantiation facts | 4 files, 200–400 | same test, with generics | nothing visible |
| A3. Encoder and file header | 2 new files, 900–1,400 | every corpus module round-trips; damaged files give an error | nothing visible |
| A4. Loader, `--extern`, exported syntax facts | 10 files, 1,000–1,500 | consumer builds with library sources deleted, and lexes no library file | faster builds with large libraries |
| A5. Stored constants and logic tables | 3 files, 150–300 | results equal source builds | small gain on every build |
| A6. Wafer support | 4 files, 200–400 | a dependency change rebuilds exactly its dependents | automatic use |
| A7. Native units: symbols, per-instance binding, runtime registration | 15+ files, 3,000–6,000 | two instances run independently; waveforms equal source builds, with and without bitpack | faster large designs |

Risks: A7 changes the runtime contract and may lose optimisation across units. Sizes are estimates.

### (b) Smaller first step: A1 to A4

Store the expanded, resolved tree with its definition and type tables. **Still redone:** declaration indexes, generic instantiation checks, constant folding, elaboration, lowering and LLVM.

Section 6 rejected the parsed-tree cache because it repeated resolution and checking. This does not repeat them, but it still stores syntax trees as bodies. The alternative is a separate resolved tree, which section 4 says is not needed.

- **Encoder cost:** the syntax tree alone has 52 types, 280 fields and 116 variants. A `macro_rules!` listing keeps this near one line per field.
- **Versioning:** accept only the exact compiler build, as rustc does; the tree has changed in 10 commits this month. The header holds format, compiler build, target, `--cfg` options, crate identity and dependency hashes.
- **Main risk:** a forgotten table gives wrong hardware silently. Running the whole corpus both ways guards against it.

### (c) Not now

Fix the three hot spots (about 4 files, under 300 lines), and do A1 because it is a real bug. For large designs, try splitting LLVM work over threads (`llvm/aot.rs`, `llvm/emit.rs`, perhaps 300–600 lines; gain not measured). That is also groundwork for A7.

## 4. Recommendation

Choose (c) now, then measure again. The fixes could bring the one-line test from 146 to about 100 ms and the 400-entity, one-used case from 1.8 to about 0.7 s, for far less code than (b). Start (b) when a real Wafer project still spends over a third of its build on dependency frontend work. Try LLVM threading before A7.

| Decision for the owner | Suggested answer |
|---|---|
| Is the goal speed, or shipping libraries without source? | Speed. Artifacts contain bodies, so they would not hide a design. |
| May bodies be stored as resolved syntax trees? | Yes; no separate tree. |
| Must artifacts survive a compiler update? | No; Wafer rebuilds them. |
| Where is a custom operator's word reserved? | Only where it is visible, as you ruled on 27 November. |
| Should core and std be prebuilt too? | Later: at most 34 ms per build after the fixes. |
| Embed library source for error messages? | Yes. |
