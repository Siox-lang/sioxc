# One pipeline for hardware and testbenches

Status: **implemented for simulation** (2026-12-24): steps 1 to 3 are done.
Step 4, the conversion to RTL, is a proposal of its own. "Today" below is how
it was on 2026-12-19.

In VHDL a testbench is an entity like any other, and a simulator compiles
every process the same way: sequential code that runs until it waits. A
combinational process is one that waits on its inputs at its end. Synthesis
reads a circuit out of that same code, separately, and rejects what has
none.

siox compiles a testbench and a piece of hardware with two different
lowerings. This proposal makes simulation one path, as GHDL and NVC have it:
every process is lowered the same way, as the code it is, and kept lean by
one pass. The simulation's job is to show the design runs and works. Turning
a design that works into a circuit is a conversion of its own, for RTL, and
comes later.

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

## How others do it

- **GHDL** shares parsing and analysis between simulation and synthesis, then
  splits. Simulation translates each process to code for GCC, LLVM or its own
  code generator; a `wait` suspends it. Its synthesis is a separate
  evaluator that unrolls loops and merges branches into multiplexers, much
  like the siox hardware evaluator.
- **NVC** lowers each process to its own IR (`vcode`) and then to LLVM. It
  keeps that IR lean as it builds it: constants fold, a store followed by a
  load of the same place forwards, identical checks are made once, and each
  value carries the range its type and arithmetic give it, so a check whose
  range already fits is dropped.
- Both check a write to a ranged subtype where it is made, and stop there.
- **CIRCT** goes the other way for SystemVerilog: processes are lowered as
  control flow and passes (promoting locals to values, unrolling, turning
  joins into multiplexers) reduce them to hardware. That is a model for the
  RTL conversion, not for the simulator.
- **rustc** leaves unrolling and range reasoning to LLVM; its MIR passes fold
  what is constant and keep what reaches LLVM small.

## Decision

1. **One lowering for simulation.** Every process becomes a control-flow
   graph through today's testbench lowering, grown where hardware needs
   more. A concurrent statement `y = f(a);` is the process that computes `y`
   and then waits for a change of what it read. A clocked process waits for
   its event.
2. **One lean pass**, run on every process before LLVM, as NVC keeps its IR:
   - a local is read as the value last written to it, where that value
     cannot have changed since;
   - arithmetic on constants is a constant, and a branch or `match` on one
     takes its arm;
   - a write nothing reads is dropped, and jumps through empty blocks chain;
   - an index whose range is known to fit loses its check: a loop variable
     lies in its loop's range, a branch bounds what it compares, a ranged
     local holds a value of its range, and a check that passed holds until
     its index changes.

   Loops stay loops, for LLVM to unroll where that pays, and branches stay
   branches.
3. **Checks where values change.** A write to a ranged local or a
   testbench's own `let` is checked where it is made, and a value outside the
   range stops the process there, as an index out of range does. A signal
   is still checked as it commits, after the delta.
4. **RTL is a conversion of a design that works.** It starts from the same
   lowered processes and does what simulation does not: promote locals to
   values, unroll loops, turn joins into selects and read out drivers,
   registers and memories, toward `rtl-interface.md`'s representation.
   Today's evaluator, which does much of this already, is where it starts.

## Rules the pass keeps

- **Lean before optimization.** What reaches LLVM is in proportion to the
  work, measured in LLVM instructions before LLVM's passes, not only in
  machine code.
- **Nothing crosses an `await`.** A value a later activation needs stays in
  the process's state.
- **Debug builds.** With `-g`, a process stays as written, so a debugger
  steps through its loops and calls.
- **Semantics stay.** A signal write takes effect after the delta its process
  ran in, and a local at once. Drivers keep their contexts. A `static let`
  stays shared state.

## Steps

Each step is its own branch and pull request, with the corpus, UI and
debugger suites green.

1. **The pass, on testbench processes**, and ranged writes that stop where
   they are made. Nothing about hardware changes. Measure testbench machine
   instructions and IR before LLVM's passes, per process, over the corpus.

   Done on `feat/one-pipeline` (2026-12-20). Over the 244 testbenches of
   the corpus, each with the same output and waveform, IR before LLVM's
   passes falls from 177,686 to 173,470 instructions and grows in no file
   but one, by 13; machine code falls from 87,678 to 87,192. A first
   version unrolled constant loops too: machine code fell to 85,158, and a
   process calling `count_ones` on an `unsigned<8>` to 46 instructions
   around hardware's 15-instruction popcount, but IR grew (by 10,000
   instructions in one file). Without it, LLVM does not unroll std's bit
   loops, and that process is 191 instructions, as before.
2. **Hardware simulated through the same path, behind a switch.** With the
   switch on, hardware items are lowered by the control-flow lowering and
   simulated as processes that wait on what they read. Compare every
   testbench of the corpus with both: the same results and waveforms, and
   simulation and compile time within 10%.

   Done. The switch lasted only as long as the comparison did.
3. **The default.** The switch flips. The evaluator no longer takes part in
   simulation.

   Done, and the evaluator is removed. What followed the switch:

   - **Wiring.** Connections and the resolution of several drivers are
     processes too, and checks and lints read what processes write
     (`ItemFacts`). A connection of a part or with a conversion takes no
     delta: the commit runs it (`src/ir/wiring.rs`), as NVC's `SOURCE_PORT`.
   - **Waits.** `await` of a condition wakes when something it reads changes,
     and no longer in every delta.
   - **Instances.** Equal instances share one compiled body
     (`src/llvm/process/shared.rs`). 256 equal registers build in 0.8 s, was
     4.5 s.
   - **Calls.** A function is called where that is less code than running it
     in place (`src/llvm/calls.rs`), with loops and recursion as well
     (`source_processes/bodies.rs`). The choice is made on the finished
     design, so hardware does not depend on it.
   - **Ranges.** Checked where a value is held or passed, in part and whole
     (`source_processes/ranges.rs`).

   Over 301 programs, LLVM lines before LLVM's passes fall from 704,019 to
   about 440,000, with the same output.
4. **RTL conversion**, its own proposal: from the lowered processes to the
   representation of `rtl-interface.md`, starting from the evaluator. Its code
   is in the history: `05a68312` is the last commit that has it, `6f96a75b`
   the last where simulation runs it.

## Risks

- **Simulation speed.** A combinational process run as code on each change
  of its inputs must keep up with today's value graphs. Step 2 measures it
  before any default changes.
- **Compile time.** The pass works per block over interned values and must
  stay a small share of a build. On the corpus it costs about 40 ms on the
  largest process.
- **Diagnostics.** What the evaluator reports (W-P019, undriven outputs and
  the like) has to come from the new path too. The UI suite pins those
  reports.

## Open questions

- Whether a hardware process with a loop bound known only at run time is an
  error only when converting to RTL (it simulates as written).
- Whether functions that `await` (procedures) need anything beyond staying
  control flow.
- How checks that hardware cannot make (an index out of range) appear in
  RTL: as assertions, or dropped.
