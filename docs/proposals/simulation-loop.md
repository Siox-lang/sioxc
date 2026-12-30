# The simulation loop

Status: **in progress** (2026-12-26). Step 1 is written on `perf/sim-loop` and
measured; it is not merged.

A compiled process is short. The kernel around it is not: it decides which
process runs, publishes what was written and wakes who waits for it. Today
that kernel is 8 to 18 times the work of the processes it serves. This
proposal makes it cheaper without changing what a simulation does: every
delta cycle stays where VHDL puts it (owner, 2026-12-26: VHDL is the mirror
and its logic is not deviated from).

## What a delta cycle costs today

Counted by instruction with callgrind, on main `43843167`.

**A chain of 16 adders** (`gchain16`: one process runs in each delta cycle),
per delta cycle:

| Part | Instructions |
| --- | --: |
| The process itself (`y = a + 1`) | 27 |
| `sx_runtime_run_test`: pick the process, call it, read its status | 213 |
| `sx_process_commit`: publish `y` and its codes | 122 |
| `sx_wake`: make the next stage ready | 82 |
| `sx_set_clear`, `sx_apply_due_events`, `sx_design_fault` | 70 |
| Total | 514 |

**1,000 counters on one clock** (`busy1000`: 1,000 processes in a delta
cycle), per counter and clock cycle. A counter is a clocked process, which
runs at both edges, and `q = r;`, which runs once:

| Part | Instructions | Of which |
| --- | --: | --- |
| The three process runs | 66 | 22 for each |
| `sx_runtime_run_test` | 249 | 82 for each run |
| `sx_process_commit` | 140 | 18 for each of 4 staged signals, 34 for each of 2 that changed |
| `sx_wake` | 128 | 28 for each of 3 waiters, 21 for each of 2 changes |
| `sx_design_fault` | 6 | a call after every run |
| Total | 590 | |

The 82 instructions around a run are: find the next member of the ready set,
test that it is not stopped, not suspended and not settling, test whether a
timed process must wait for hardware, note the current process, fetch and
test the entry, call it, ask the design whether it failed (a call), test
the suspension kind, branch on the status through a table, and mark a
process that completed as stopped unless it is reactive. All of it is right
for a `process` of a test that awaits. A reactive process of hardware needs
almost none of it: it is never suspended, never settles, and returns
"completed".

A plain `q = r;` is one such run, one staged signal, one change and its
waiters: about 180 instructions for one that copies a word. 353 of the 1,476
reactive processes of the corpus are such copies. They stay processes with
their delta cycle, as `q <= r;` in VHDL; they get cheaper as the kernel does.

## What the processor adds

Instructions are half of it. The scheduler calls a process through a table,
and the processor has to guess where that call goes. Counted with the
processor's own counters (Ryzen 9700X):

| Design | Runs of a process | Calls guessed wrong |
| --- | --: | --: |
| 1,000 counters, 2,000 clock cycles | 6.0 million | 5.9 million |
| Chain of 64, a step | 64 | 59 |
| Chain of 16 with a copy in each stage, a step | 33 | 31 |
| Chain of 16, a step | 19 | 2.5, or 8 after step 1 |
| Chain of 16 linked through a test's variables, a step | 17 | 15, or 0 after step 1 |

A wrong guess costs about 50 cycles, as much as 150 instructions. In the
1,000 counters it is about half of the 260 cycles a counter's clock cycle
takes. The cause is in the compiled design: each instance has its own copy
of each process (2,000 functions of the same 110 bytes for the 1,000
counters), so one call in the scheduler has 2,000 targets, more than a
processor remembers. In the small chains it is luck: the same design guesses
right or wrong as the code around the call moves, which is why a step of
this proposal can make one chain slower and another faster while both run
fewer instructions.

## Steps

Each step is a pull request of its own, with these two counts before and
after, the times of the benchmarks, and the full run.

1. **Run a plain process plainly.** One byte for each process says whether
   it is plain: reactive, of the running test, not stopped. The loop over the
   ready set calls a plain process and looks at one thing afterwards: whether
   the status is "completed" and nothing failed. Anything else, and every
   process that is not plain, takes the path of today. The design's failure
   is a word the loop reads (`range`, `index` and `arithmetic` errors or'ed
   where they are set, or three loads), not a call. Aim: 82 to under 20 for a
   run.

   Written, except the failure word: the state of a process is one record of
   eight bytes (`sx_process_state`), all zero for a plain process that may
   run; the ready set is read a word at a time. The 1,000 counters: 590 to
   452 instructions a counter and clock cycle, 49.6 to 43.8 ns. The chains
   run 4% fewer instructions and are faster or slower by the guesses above
   (16 adders 295 to 351 ns, 16 linked through variables 286 to 269). The
   corpus prints the same and its waveforms hold the same values.

2. **Wake by the same byte.** A waiter that is plain is made ready by setting
   its bit; the four tests of today are for the others. The lists of awaited
   conditions are only walked for a signal that has one. Aim: 28 to under 10
   for a waiter, 21 to under 10 for a change.

   Written: 28 to 18 for a waiter, 21 to 14 for a change. The lists of
   conditions are skipped in a design that awaits none (`sx_condition_count`).
   Since then the waiters of a change are kept as (word, bits) and woken 64 at a
   time: 15 to 22% of the time of a run with 1,000 or 10,000 registers.

3. **Commit what is needed.** `old` and the event flag of a signal are kept
   for every signal that changes, and reset in the next commit. Only a signal
   whose `::old`, `::event` or edge something reads needs them; the compiler
   knows which. A signal of one word, which most are, is published by a load,
   a compare and a store, without the walk over the shapes. Aim: 18 to under
   10 for a staged signal, 34 to under 15 for one that changed.

   Written in part: a signal that is assigned the value it has is not listed
   for the commit, which would find it unchanged (`sx.process.mark.changed`).
   Half of what a design stages is that: the codes of a vector that is
   known, a register that keeps its value. The last write of a delta cycle
   still counts: a signal that is listed stays listed, so a write that is
   taken back is published as before, and a ranged signal is always listed,
   since its range is checked when it commits. It is the step that shows in
   the chains, where the commit lies between one process and the next (the
   table under step 5). `old` and the event flag are as they were.

4. **What every delta cycle pays.** Outside the runs, a delta cycle of the
   chain costs about 250 instructions: two passes over the ready set (the
   first only asks whether any hardware is ready, which matters when a timed
   process of the test is), the call for due events when none is due, the
   storages and wiring of a commit when nothing they read changed, clearing
   a set by walking it, and the delta limit. Each is a test of a counter or a
   flag first. Aim: under 80.

   Written so far: whether hardware is ready is asked when a timed process
   of the test is met, not in every delta cycle, and the due events are
   called for when one is due.

After steps 1, 2 and this much of 4, by instruction and by time:

| Design | Before | After |
| --- | --: | --: |
| 1,000 counters, a counter and clock cycle | 590, 49.5 ns | 401, 42.2 ns |
| Chain of 16, a delta cycle | 514 | 436 |
| Chain of 16, a step | 300 ns | 223 ns |
| Chain of 16 linked through variables, a step | 283 ns | 239 ns |
| Chain of 16 with a copy in each stage, a step | 734 ns | 728 ns |

The last is held by the wrong guesses: 31 of its 33 calls a step.

5. **One entry for a process of an entity.** The processes of the instances
   of one entity already share a body (`sx.process.body.N`), which is given
   the signals that differ. Each still had an entry of its own that called it
   with its signals, and LLVM put the body back into every entry: 2,000
   functions for 1,000 counters, and as many targets for the scheduler's
   call.

   Written: the processes share the entry too (`sx.process.run.N`). The
   scheduler hands it the list of the signals of the process it runs
   (`sx_process_contexts`), and the entry calls the body with them. An
   instance adds a list for each of its processes and no code. The call has
   as many targets as the design has kinds of process, the 1,000 counters
   two, and is guessed right: 5.9 million wrong guesses of 6.0 million calls
   are 538.

| Design | Before | Steps 1, 2, 4 | And 5 | And 3 |
| --- | --: | --: | --: | --: |
| 1,000 counters, a counter and clock cycle | 49.8 ns | 42.1 ns | 16.7 ns | 15.9 ns |
| Chain of 256, a step | 5,915 ns | | 3,489 ns | 3,301 ns |
| Chain of 64, a step | 1,353 ns | | 1,105 ns | 773 ns |
| Chain of 16 with a copy in each stage, a step | 737 ns | 730 ns | 600 ns | 434 ns |
| Chain of 16, a step | 279 ns | 223 ns | 348 ns | 243 ns |
| Chain of 16 linked through variables, a step | 285 ns | 241 ns | 329 ns | 248 ns |

   With step 5 alone the last two were slower than before it, by 8 ns a
   delta cycle. Sixteen processes that run one after another, each woken by
   the one before, are a pattern short enough for the processor to learn, and
   with an entry each it ran the next process before the scheduler had
   worked out which it was. Shared code cannot be run ahead that way: which
   signals it works on comes out of the ready set, through the wake-up of the
   commit before. Twice as many processes in the same order (the fourth row)
   are already past what the processor learns, and a design where several
   processes are ready at once does not wait at all, since the ready set is
   known before they run. Step 3 shortens the commit that the wait goes
   through, and the two are faster than on main again, though not than with
   an entry each and the guesses right.

   What shortens that wait further is what shortens the commit and the
   wake-up, and one load less in the body: the list can hold where a signal
   lies beside its id, in place of the lookup in `sx.signal.offset` for
   every read and write. Not written.

   Fewer instructions alone no longer show. A loop for plain processes in a
   function of its own, without the values the loop of a test keeps around
   the call, ran 8% fewer instructions for the 1,000 counters in the same
   time, and more for a chain; it is not in. What is left is measured by
   time, not by count.

   A shared entry is also what machine code for a compiled library needs
   (step 7 of `compiled-libraries.md`): code for an entity that does not
   know where it will be instantiated.

With the first four, a counter's clock cycle is about 150 instructions
instead of 590, and a delta cycle of the chain about 130 instead of 514.

## What each step must keep

- The delta cycles: what runs in which, and what it sees. No process is
  merged into another, no signal is published sooner or later.
- The order of the processes within a delta cycle, by their number: what a
  test prints and which of two failures is reported depend on it.
- Every check and its message: a range, an index, arithmetic, the delta
  limit, a process that returns a status it may not.
- Waveforms, `sx_set` and `sx_read` of a design built as an object, and the
  debugger's view of the current process.
- A test that suspends, settles, stops or finishes behaves through the path
  of today, unchanged.

Tests per step: the corpus with outputs and waveforms compared against the
compiler before the step; the two counts above in the pull request; where a
step adds a table or a flag, a test in `tests/` that a process which is not
plain (a test's `process` with `await`, one that stops, one that fails a
check) still takes the full path and reports what it did.

## Not in this proposal

- **Fewer delta cycles.** A levelized or merged schedule, as Verilator has,
  changes what VHDL defines.
- **Several threads.** `docs/proposals/multiprocess.md`.
- **Assignments that run as one group.** `docs/proposals/assignment-grouping.md`.
- **Removing `q = r;`.** Decided against; see `signal-aliases.md`.
