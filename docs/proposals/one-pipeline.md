# One pipeline for hardware and testbenches

Status: **proposal** (2026-12-19). Nothing here is implemented.

In VHDL a testbench is an entity like any other, and a simulator compiles
every process the same way: sequential code that runs until it waits. A
combinational process is one that waits on its inputs at its end. Synthesis
reads a circuit out of that same code and rejects what has none.

siox compiles a testbench and a piece of hardware with two different
lowerings. This proposal makes them one: every process is lowered the same
way and simplified by the same pass, and hardware is what that pass reduces
to values.

## Today

Both paths end in Process IR, and one LLVM emitter
(`src/llvm/process/entry.rs`) compiles both. They differ in how source becomes
Process IR.

- **Hardware** (an `impl`'s statements, combinational and clocked processes)
  goes through the `Lowering` evaluator (`src/ir/lower/body.rs`, `control.rs`,
  `calls.rs`). It runs the source in the compiler. It inlines every call as an
  expression. It unrolls a `for` by substituting each index into a copy of the
  body's syntax and lowering that copy again. It folds what it knows. A
  process comes out as one block: staged signal writes of value graphs over
  the inputs, then a return.
- **Testbenches** (`process { ... await ... }`, initializers) go through the
  control-flow lowering (`src/ir/lower/source_processes.rs` and
  `source_processes/cfg_calls.rs`, about 22,000 of the 49,000 lines in
  `src/ir/lower`). A process becomes blocks joined by goto, branch, `for`,
  `match` and suspend. A call is inlined as a value only when its body is
  `let`, `if`, `match` and `return` (`inline_value_statements`). Any other
  body is copied in as blocks that run at run time, or called as a shared
  function. Loops stay loops.

Each path falls back on the other:

- A hardware loop whose bound is not constant cannot be unrolled. Its item is
  simulated as a control-flow process instead (`Design::procedural_items`,
  warning W-P019).
- A testbench call whose body loops or reassigns a local does not become a
  value. It becomes blocks.

### What two paths cost

The same source gets different code depending on where it is written.
`x.count_ones()` on an `unsigned<8>`:

| Where | Machine instructions |
| --- | --- |
| hardware | 18 |
| testbench | 558 |
| testbench, with the fixes of 2026-12-19 | 200 |

Hardware unrolls std's step loops, and each guard (`if k < x::length`) is
decided at compile time. A testbench ran the same loops at run time, over
locals kept in module globals that LLVM could not see through. The fixes of
2026-12-19, on the integration branch and not yet merged, did three things: they kept such locals in the activation, gave
loops a shape LLVM can count, and folded calls of integer functions on
constants. The rest of the gap is the compile-time evaluation hardware has
and testbenches lack.

Each feature and fix is written twice or reaches one side only:

- `for v in ARR` in hardware dropped its body (#207), which a testbench ran.
- Width generics (`fn width<W: integer>(x: unsigned<W>)`) were bound by the
  testbench's block inliner and not by its value inliner (#415). One lowering
  even has two inliners.
- An optimization of value graphs runs where the graphs are: the merging of
  element loops in the packed-storage work skips testbench processes.

## Decision

Every process is lowered one way and reduced one way.

1. **One lowering.** Every process becomes a control-flow graph through
   today's testbench lowering, grown where hardware needs more. A concurrent
   statement `y = f(a);` is the process that computes `y` and then waits for a
   change of what it read. A clocked process waits for its event. Hardware has
   no lowering of its own.
2. **One reduction.** A Process IR pass, run on every process, turns each
   stretch of the graph that cannot `await` into values:
   - a local becomes the value last assigned to it, and where branches join,
     a select of their values;
   - a `for` over a constant range unrolls, its variable a constant in each
     copy; a bound is evaluated after the constants that reach it, so
     `0..clog2(x::length)` is constant;
   - a branch or `match` on a constant takes its arm;
   - a call is inlined where its body reduces. It stays a call of one shared
     copy when it is large or `#[inline(never)]`, by the rules calls follow
     today;
   - checks (index, arithmetic) stay on the values that carry them.

   A hardware process is one that reduces to a single stretch. Its value
   graph is today's, made by this pass. A testbench gets the same reduction
   between its `await`s.
3. **The circuit is read from the reduced form.** Drivers, resolution,
   sensitivity, event conditions and the RTL forms come from a process that
   reduced. One that did not (a loop bound known only at run time) is
   simulated as written, with W-P019, as today.
4. **The evaluator goes.** The hardware lowering's own call inliner, unroller
   and folder are removed once nothing uses them.

## Rules the reduction keeps

- **Lean before optimization.** It folds what the source fixes, so what
  reaches LLVM is in proportion to the work. It is measured in IR values and
  in LLVM instructions before LLVM's passes, not only in machine code.
- **Nothing crosses an `await`.** A value a later activation needs stays in
  the process's state.
- **Unrolling has a budget in testbenches.** A loop whose unrolled and folded
  copies exceed the budget stays a loop. Hardware unrolls in full, as now: a
  circuit has no loops.
- **Debug builds.** With `-g`, hardware reduces as it must, and each value
  keeps its source location. Testbench regions stay as written, so a debugger
  steps through their loops and calls.
- **Semantics stay.** A signal write takes effect after the delta its process
  ran in, and a local at once. Drivers keep their contexts. A `static let`
  stays shared state.

## Steps

Each step is its own branch and pull request, with the corpus, UI and
debugger suites green.

1. **The reduction, on testbench regions.** Write the pass and run it on
   procedural processes. Nothing about hardware changes. Measure testbench
   machine instructions and IR before LLVM's passes, per process, over the
   corpus. `count_ones` in a testbench should come within a few instructions
   of hardware.
2. **Hardware through the same path, behind a switch.** With the switch on,
   hardware items are lowered by the control-flow lowering and the
   reduction. Compare every hardware process of the corpus with the
   evaluator's: the same test results, value graphs no larger, and compile
   time within 10%.
3. **The default.** The switch flips. The evaluator stays for one release, for
   comparison.
4. **Removal.** The evaluator's hardware paths go, and with them the
   fallbacks between the two lowerings. Done: `05a68312` is the last commit
   that has its code, `6f96a75b` the last where it runs.

## Risks

- **Compile time.** Unrolling and folding a graph must be as fast as the
  evaluator walking syntax. A 64-bit `leading_zeros` once took over 300 s to
  compile, through a support check that recursed without a memo. The
  reduction memoizes per value and works on interned values, never on copies
  of syntax.
- **Hardware semantics.** Step 2 compares both paths process by process
  before any default changes.
- **Diagnostics.** What the evaluator reports (W-P019, undriven outputs and
  the like) moves with it. The UI suite pins those reports.
- **Overlap.** Work under way on interning values in the arena touches
  `lower.rs` and `source_processes.rs`. The reduction should build on
  interned, canonical values, so that work lands first.

## Open questions

- The testbench unrolling budget, counted in values after folding.
- Whether a hardware process with a run-time loop bound stays a simulated
  process (VHDL allows one in simulation) or becomes an error outside
  testbenches.
- Whether functions that `await` (procedures) need anything beyond staying
  control flow.
