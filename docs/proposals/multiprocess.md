# Several threads for one simulation

Status: **proposal**, not implemented (2026-12-30). Nothing of it is in the
compiler or the runtime; the numbers come from a prototype outside the
repository. It replaces the text of 2026-10-06, which was older than most of
today's runtime. Verilator was read and measured beside it (2026-12-30): see
"How Verilator does it".

## Decision

Keep many processes on few host threads, as now, and let the processes that are
ready in one delta cycle run on several of them. One thread stays the default,
and what a simulation prints, reports and writes is the same byte for byte with
any number of threads. The Process IR, the entries, the scheduler and the
delta cycles stay as they are. No keyword, no coroutines, no interpreter, no
generated C and no simulation runner in the compiler.

What the measurements below say about it:

- It pays for a design with about a thousand processes ready in a delta cycle
  or more: 2.0 to 2.4 times as fast on four threads for four of the five
  measured, 1.7 for the fifth. Below a few hundred it is slower than one thread.
- Running only the process bodies on threads is not enough: at best 1.4 times.
  The commit and the wake-up have to go with them.
- No program of the corpus comes near. The most processes any of them has ready
  is 39, the average is 2.
- With a waveform file open, 72 to 97% of the time is spent writing it, and no
  thread here helps with that. Verilator writes VCD on several threads and gains
  1.0 to 1.4 times by it; its writer on one thread is what is fast.
- Verilator on one thread is 10 to 70 times as fast as today's kernel on these
  designs. No number of threads makes up for that.

So the order proposed is: the work that helps one thread first, then the
state of a run behind a pointer, which has other uses, and the threads when a
design asks for them.

## What is true today

### The pieces

| Where | What it does |
| --- | --- |
| [src/ir/process.rs](../../src/ir/process.rs) | `Design::process_ir`: the control flow of every process, its locals, the storages of tests, activation, sensitivity and suspension. |
| [src/llvm/process/entry.rs](../../src/llvm/process/entry.rs), [shared.rs](../../src/llvm/process/shared.rs) | The native entry of a process. Processes that differ only in their signals share one, `sx.process.run.N`. |
| [src/llvm/emit.rs](../../src/llvm/emit.rs), [emit/wiring.rs](../../src/llvm/emit/wiring.rs) | The state of the signals, the staging helpers, `sx_process_commit` and the wiring it runs. |
| [src/llvm/process/metadata.rs](../../src/llvm/process/metadata.rs) | The constant tables the runtime reads: entries, contexts, activations, waiters, conditions, sites. |
| [src/llvm/split.rs](../../src/llvm/split.rs) | Divides a module into codegen units. State that two units use gets a hidden external name. |
| [runtime/process.c](../../runtime/process.c) | Ready sets, time, events, suspension, host services. The same object for every design. |
| [runtime/main.c](../../runtime/main.c), [wave.c](../../runtime/wave.c) | Selects and reports tests; writes VCD and FST. |

Hardware and tests both run as processes, on this one path.

### The entry

Process ABI 28 (`SX_PROCESS_ABI`):

```c
uint8_t entry(uint32_t resume_block, const uint32_t *signals);
```

`resume_block` is where the process goes on. `signals` is the list of signals
of this process where the entry is shared (`sx_process_contexts`), and null
otherwise. The result is completed, suspended, stopped, finished, settling or
unsupported. Where and when to resume goes to the runtime through hooks
(`sx_runtime_suspend_time`, `sx_runtime_suspend_condition` and others) which
note it in runtime globals, not in the result.

A process has no native stack while it does not run. It may go on on another
thread than it stopped on; it never runs on two.

### Where mutable state lives

All of it is in globals: one linked design holds one run.

| State | Where | Written by |
| --- | --- | --- |
| Signal values: `cur`, `old`, `event`, `pending`, a packed struct `sx.state` each | emitted (`state_globals`) | processes write `pending`; the commit the others |
| `sx.process.valid`, a byte a signal; `sx.process.staged` and its count, the list of what is staged | emitted (`process_staging_globals`) | processes (`sx.process.mark.changed`), cleared by the commit |
| `sx_process_changes` and its count | emitted, read by the runtime | the commit |
| `sx.wiring.ready`, `.start`, `.fresh`, `.root` | emitted (`wiring.rs`) | the commit, the reset |
| Locals a process keeps over an `await`, and where its loops are: `sx.process.local.P.L`, `sx.process.loop.*` | emitted (`declare_state`). One no activation hands on is an `alloca` (`activation_locals.rs`); a shared body has no others. | its process |
| Variables of a test: `sx.process.storage.N`, with `.seen`, `.old` and the codes beside them; `storage.changed`, `storage.dirty`, a byte each | emitted (`state.rs`, `flags.rs`) | processes of the test, the commit |
| Failures: `index_error`, `index_value`, `range_error`, `range_value`, `range_site`, `arith_error`, `arith_kind`, `process_stop` | emitted | any check that fails, in a process or in the wiring |
| With `-g`: `sx.debug.*`, copies for the debugger | emitted (`debug.rs`) | processes |
| `sx_current_process`, `sx_suspension_kind`, the two resume blocks | runtime | the scheduler and the hooks |
| `sx_events`, `sx_sequence`, `sx_armed_timeouts`, `sx_now` | runtime | hooks, the scheduler |
| `sx_error` (the first message), `sx_warnings` | runtime | any service that fails |
| `sx_format*`, `sx_notation*`: the text being formatted | runtime | `print!`, a failed `assert!`, strings |
| `sx_random_state` | runtime | `rand`, `randint`, `uniform`, `seed` |
| `sx_strings`: strings and growable arrays by handle | runtime | services of tests |
| `sx_frame_stacks`, a stack for each process; `sx_stack_base` | runtime | recursion in a test |
| `sx_schedule`: the ready sets and one record of eight bytes for each process (`sx_process_state`) | allocated by each run | the scheduler |
| The waveform writer's last values and files | `wave.c` | the scheduler |

`sx_random_state` starts anew with each test, so what a test draws does not
depend on the tests before it. `sx_warnings` counts over all of them.

### The order of a delta cycle

`sx_runtime_run_test`, for the delta cycles after the declarations have run:

1. **Run.** Every member of the ready set, by process number. The set does not
   change while they run. After each: did the design fail (`sx_design_fault`,
   the latches or'ed)? Then the test ends there, and the processes with higher
   numbers do not run. A plain process (`sx_process_state` all zero) that
   completed needs nothing else. For the others the status and the suspension
   are noted. `stop()` and `finish()` end the test after this delta cycle's
   commit, so the rest of the set still runs.
2. **Due events.** Delayed writes due now, a zero delay included, are staged
   (`sx_process_apply_scheduled`), and processes whose time has come go to the
   next ready set, in the order of due time and then of `sx_sequence`.
3. **Commit** (`sx_process_commit`):
   1. the `event` flags of what the last commit changed are taken back;
   2. every signal on the staged list is published: `old` and `cur` advance,
      `event` is set, and it goes on the list of changes if it differs. A value
      equal to the present one was not listed in the first place;
   3. the wiring that reads signals runs, in a fixed order, each wire once;
   4. the variables of tests get the values written to them
      (`sx.process.commit.storage`);
   5. the wiring that reads those variables runs;
   6. what did not change of a value that several signals hold gets its present
      value as `old` (`keep_values_whole`), which is VHDL's `'last_value`.
4. **Settled?** If nothing changed, the waveform is sampled and processes that
   wait for the design to settle are released.
5. **Wake** (`sx_wake`). For each change its waiters become ready, and the
   processes awaiting a condition that reads it. The sets are exchanged.
6. The delta limit is counted.

When nothing is ready the waveform is sampled, time advances to the next event,
the events due are applied, and a commit and a wake-up follow as above. A
process whose time has come runs in the first delta cycle of that time, beside
those that the writes due then wake.

Before all this the declarations of the test run, one after the other, through
the same loop. They may take time. Then the hardware and the processes of the
test start together, in the first delta cycle of time zero, as in VHDL.

This order stays. Threads change who does steps 1, 3.1, 3.2 and 5, and nothing else.

## What VHDL allows

In a delta cycle every process reads the values of the last update and
schedules its own (IEEE 1076, 14.7.5). VHDL does not say in which order the
processes of a cycle run, because nobody can see it. The same holds here: a
process reads `cur`, `old` and `event`, which only the commit writes, and
writes `pending`, which only the commit reads. So the processes ready in one
delta cycle are independent, except through what is not a signal.

This is all that is not, in today's compiler:

| What | Who reaches it | Shared? |
| --- | --- | --- |
| Locals, loop state | the process | No. Private, whatever thread it runs on. |
| A `Vec` or `String` that a test declares (`ProcessStorage::is_variable`) | processes of the test | **Yes**, written at once and seen at once. |
| Any other `let` a test declares | processes of the test | It is a signal: read as committed (`.seen`). But `storage.dirty` and the first `.old` are set by the writer, and two processes may write one. |
| An `impl`-level `let` of an entity | processes of the instance | It is a signal. The old text called this immediate storage that several processes touch; it no longer is. |
| **`static let` in a function** | every process that calls it | **Yes**, written at once and seen at once, in the order of the processes. Hardware cannot reach one (`E-P008`). |
| **Several processes that write parts of one packed signal** | hardware too | **Yes**, see below. |
| **The staged list and its count** | every process that writes | **Yes**: one counter. |
| **The failure latches, `process_stop`** | every process with a check | **Yes**: the first by process number is the one reported. |
| **`after`** | hardware and tests | **Yes**: one event list, and `sx_sequence` decides between events of one time. |
| **`await`** | tests | **Yes**: one suspension record, the event list, the timers a met `await … for` disarms. |
| **`print!`, `warn!`, `assert!` with a message** | tests | **Yes**: one format buffer, one output, one error. |
| **`rand` and the like, files, strings, growable arrays** | tests | **Yes**: the generator's state, handles in the order they are made, the files. |
| **`extern "C"`** | tests and hardware | **Yes, unknown.** The compiler cannot see what C does. |
| The depth check of recursion (`sx_stack_base`) | tests | It compares with the main thread's stack, so it is wrong on any other. |
| Waveform sampling | the scheduler, between delta cycles | No process is running then. |
| `sx.debug.*` of a `-g` build | every process | **Yes**: one buffer for each width. |

The type checker already refuses `print!`, `assert!`, `warn!`, `await`,
`rand`, `static let` and everything that reaches them in the hardware of an
entity (`E-P008`). What is left there is the staged list, the latches, parts of
a signal, `after` and `extern "C"`. In the LLVM IR of the 271 programs of the
corpus, 1,408 processes are reactive and not wiring:

| Of 1,408 reactive processes | |
| --- | --: |
| call a service of the runtime (31 `after`, 20 `assert!` beside a test's processes) | 51 |
| call C or the C math library | 10 |
| write a part of a signal | 44 |
| none of these | at least 1,303 (93%) |

### Two processes, one packed signal

```siox
process { if clk.rising() { v[0] = not v[0]; } }
process { if clk.rising() { v[1] = not v[1]; } }
```

Each element has a driver of its own, as in VHDL, and the two do not conflict
(`element_writers.rs`). But they share a word: `sx.process.stage.masked.iN`
reads `pending`, changes its bits and writes all of it back, and the first
write of a delta cycle copies `cur` there. On two threads one of the two gets
lost. The prototype shows it: 128 such processes give
`ffffffff…` on one thread and another wrong number in each run on four.

Whole signals of their own are safe side by side: `sx.state` is packed to
bytes, no two signals share one, and a store of one byte does not touch its
neighbour. With `bitpack` they share words, so there every write is of this kind.

## Measurements

On an i7-5820K (6 cores, 12 threads, 3.3 GHz) with main `f634df79`. Best of 7
or 9 runs, with the other heavy jobs of the machine locked out. The designs are
generated:

- **counters**: N instances of a 16-bit counter on one clock. A clocked process
  and `q = r;` each.
- **mixers**: the same with 64 bits and 32 rounds of shift, xor, multiply and
  add in place of `r + 1`. A long body.
- **pipelines**: N stages of 32 bits, each a register, `q = r;` and a stage of
  logic, in rows of 50.
- **chain**: 256 adders, one after the other.
- **wide test**: 64 processes of a test, each drives and checks a counter of its
  own with `await clk.falling()`.

### How many processes are ready

| Design | Delta cycles | Processes run | Ready in most of the work |
| --- | --: | --: | --- |
| 1,000 counters | 50,002 | 30.0 million | 1,000 in 60% of the cycles, 1 (the clock) in 40% |
| 10,000 counters | 5,002 | 30.0 million | 10,000 in 60%, 1 in 40% |
| 1,000 mixers | 20,002 | 16.0 million | 1,000 to 2,000 in 60%, 1 in 40% |
| Pipeline, 1,000 stages | 24,004 | 16.0 million | about 1,000 in 67%, 1 in 33% |
| Pipeline, 5,000 stages | 4,804 | 15.9 million | about 5,000 in 65%, 1 in 33% |
| Chain of 256 | 5,160,002 | 5.2 million | 1 in all of them |
| Wide test | 180,010 | 11.6 million, 45% of them the test's | 64 to 128 in 56%, 1 in 44% |

The 260 programs of the corpus with a test, together:

| Processes ready | Delta cycles | Process runs |
| --- | --: | --: |
| 1 | 62.2% | 29.3% |
| 2 to 3 | 25.6% | 29.5% |
| 4 to 7 | 9.1% | 21.6% |
| 8 to 15 | 2.4% | 11.4% |
| 16 to 31 | 0.6% | 5.8% |
| 32 to 39 | 0.1% | 2.3% |

That is 2,970 delta cycles and 6,298 runs for the whole corpus. Its programs
are there to be right, not to be long, so they say what small designs look like
and nothing about large ones.

### Where the time goes

Share of a run's time, from the processor's time stamp at the end of each phase,
and the share of the process bodies alone, from sampling:

| Design | A delta cycle | Running (of it bodies) | Commit | Wake | Rest |
| --- | --: | --: | --: | --: | --: |
| 100 counters | 0.9 µs | 44% (21%) | 29% | 22% | 5% |
| 1,000 counters | 8.0 µs | 46% (23%) | 30% | 23% | 1% |
| 10,000 counters | 82 µs | 46% (23%) | 31% | 22% | 1% |
| 1,000 mixers | 14.5 µs | 57% (38%) | 27% | 16% | 0% |
| Pipeline, 1,000 stages | 14.8 µs | 46% (30%) | 38% | 15% | 1% |
| Pipeline, 5,000 stages | 77 µs | 44% (28%) | 41% | 15% | 0% |
| Chain of 256 | 0.07 µs | 31% (21%) | 16% | 11% | 42% |
| Wide test | 1.7 µs | 39% (18%) | 42% | 16% | 3% |

(The chain's cycle is so short that reading the clock is part of it.) Even
32 rounds of arithmetic a clock leave more than half of the time to the kernel.
This is `simulation-loop.md` seen from the other side: it counts instructions
for each run, and what it takes off the commit and the wake-up also comes off
the serial part here.

With a waveform file:

| Design | Time of a run, against none | Sampling and writing |
| --- | --: | --: |
| 1,000 counters, VCD / FST | 20 / 15 times | 95% / 93% |
| Pipeline of 1,000, VCD / FST | 39 / 34 times | 97% / 97% |
| Wide test, VCD / FST | 5.4 / 3.6 times | 79% / 72% |

These were measured while a sample compared every signal of the design. It now
looks at those that changed, so a design at rest costs next to nothing; one in
which everything changes still pays for the writing.

### What the prototype does

The prototype is the emitted LLVM IR of these designs with the staged list, the
change list and the latches made thread-local, linked with a copy of
`process.c` that has a pool. The ready set is cut into as many pieces as there
are threads, by process number. Two forms:

- **bodies**: the pieces run on the pool; the staged lists are joined in order;
  commit and wake-up are as today.
- **whole cycle**: after all bodies are done each thread commits what it staged
  and wakes into a ready set of its own; the sets are joined.

Fewer than 64 ready processes are run by one thread. The waveforms of both forms
are the same bytes as today's for the 1,000 counters, the mixers and the
pipeline over 40 clock cycles, on 2, 4 and 6 threads, five runs each.

Speed against today's one thread. "Bound" is Amdahl's: what the measured share
allows if the parallel part were divided perfectly and handing out cost nothing.

| Bodies only | 2 | 4 | 6 | 8 | Bound for 4 / 8 |
| --- | --: | --: | --: | --: | --: |
| 100 counters | 0.73 | 0.62 | 0.61 | 0.51 | 1.5 / 1.6 |
| 1,000 counters | 1.09 | 1.13 | 1.15 | 0.89 | 1.5 / 1.7 |
| 10,000 counters | 1.14 | 1.22 | 1.23 | 0.92 | 1.5 / 1.7 |
| 1,000 mixers | 1.21 | 1.33 | 1.36 | 1.17 | 1.7 / 2.0 |
| Pipeline, 1,000 stages | 1.11 | 1.16 | 1.15 | 0.97 | 1.5 / 1.7 |
| Pipeline, 5,000 stages | 1.13 | 1.19 | 1.21 | 1.08 | 1.5 / 1.6 |
| Wide test | 0.85 | 0.77 | 0.77 | | 1.4 / 1.5 |

| Whole cycle | 2 | 4 | 6 | 8 | Bound for 4 / 8 |
| --- | --: | --: | --: | --: | --: |
| 100 counters | 0.69 | 0.54 | 0.52 | 0.51 | 3.5 / 5.9 |
| 1,000 counters | 1.37 | 1.68 | 1.84 | 1.43 | 3.9 / 7.6 |
| 10,000 counters | 1.47 | 2.05 | 2.27 | 1.72 | 3.9 / 7.8 |
| 1,000 mixers | 1.55 | 2.24 | 2.53 | 2.06 | 3.9 / 7.7 |
| Pipeline, 1,000 stages | 1.58 | 2.20 | 2.56 | 2.02 | 3.9 / 7.7 |
| Pipeline, 5,000 stages | 1.62 | 2.39 | 2.61 | 2.23 | 4.0 / 7.8 |

Eight threads share six cores here, and the threads of the prototype wait
spinning, so that column is a warning and not a forecast: a machine with
eight cores would likely be somewhat above the column for six.

Amdahl's bound is far off, for reasons that can be named:

- **Handing out costs.** A round of the pool with no work takes 170 to 240 ns
  for 2 to 6 threads. The whole cycle needs two. 100 counters are 1.5 µs of
  work in a cycle, before any signal has moved between two cores.
- **Signals move between cores.** With bodies only, one thread commits what the
  others have just written, line by line from their caches. This is the likely
  reason it gets so little of what the bound allows; it was not measured apart.
- **A clock's fan-out is one change.** The commit of `clk` has one signal and a
  thousand waiters, and one thread wakes them all. In the counters that is two
  of three wake-ups. It need not be: a list of (word, bits) for a change sets 64
  of them with one `or`. The runtime does so by now, and the tables above are
  from before. Tried with the lanes, it also helps one thread:

| Whole cycle, with that wake-up | 1 | 2 | 4 | 6 | 8 |
| --- | --: | --: | --: | --: | --: |
| 1,000 counters | 1.10 | 1.58 | 1.99 | 2.25 | 1.74 |
| 10,000 counters | 1.10 | 1.72 | 2.58 | 3.14 | 2.23 |
| 1,000 mixers | 1.08 | 1.76 | 2.54 | 2.86 | 2.48 |
| Pipeline, 5,000 stages | 1.05 | 1.72 | 2.71 | 2.48 | 2.05 |

Where it starts to pay, the whole cycle without the better wake-up:

| Design | 2 | 4 | 6 |
| --- | --: | --: | --: |
| 200 counters | 0.97 | 0.82 | 0.76 |
| 400 counters | 1.23 | 1.35 | 1.33 |
| 100 mixers | 0.88 | 0.82 | 0.78 |
| 400 mixers | 1.40 | 1.78 | 1.78 |

So the smallest set worth sharing out is a few hundred processes, less if their
bodies are long. What to expect of a design with thousands ready, on a machine
with that many cores free: 1.5 to 1.7 times on two threads, 2 to 2.7 on four,
and on eight not much more than the 2.3 to 3.1 measured on six.

### Shapes that threads do not help

- A chain, or any design with a few processes ready in each cycle. A cycle of
  the chain takes less time than handing out does.
- A test with many processes of its own: they print, wait and check, and stay on
  one thread (below).
- A run that writes a waveform.
- A run of many short tests. See "One thread for each test" below.

## How Verilator does it

Read in its source and in its `docs/internals.rst` ("Multithreaded Mode") at
`ad15018`, version 5.055, and measured.

### What it runs in parallel

Not processes, and not what happens to be ready. Verilator takes the whole
design apart when it compiles it, and one evaluation is one pass over it:

1. **One order.** All statements go into one graph of who writes what who reads.
   Clocked logic runs first, then the logic behind it in the order of the data,
   each once. The delta cycles of the language are gone; only derived clocks and
   loops of logic make it go round again.
2. **Macro tasks.** Pairs of nodes joined by an edge are merged, each time the
   pair that makes the longest path through the graph grow least, until some
   tens of tasks are left. A register and the logic behind it so end up in one
   task. The cost of a node is an estimate from its number of instructions.
3. **A fixed plan.** Each task gets its thread and its place in that thread's row
   when the design is compiled, with 30% added to the time of a task seen from
   another thread, as the estimates are off. An attempt to hand out tasks at
   run time was slower, their documentation says.
4. **Waiting for one another, not for all.** A thread has one word, on a cache line
   of its own: the place of the last task it finished. Who needs a task reads
   that word until it is far enough. A dependency costs one line moved between
   two cores, and no atomic addition. All threads meet once, at the end.
5. **Data beside its user.** Variables are laid out by the set of tasks that touch
   them, and each group starts a cache line.
6. **Too little work is not shared out.** The estimated cost of what the clocks
   that fired guard is added up first. Below a limit the calling thread does it alone.

Everything else stays on the calling thread: the testbench, VPI, the files. A
C function (DPI) runs on any thread only if it is declared `pure`. `$display`,
`$stop` and `$finish` wait for the end of the evaluation, so code after a `$stop`
may still run. The number of threads is fixed when the model is compiled.

### What it gains

On a Ryzen 7 9700X (8 cores), best of 5, each design with every instance
different and all of them seen at the output. Nanoseconds a clock cycle:

| Design | 1 thread | 2 | 4 | 8 | Gain of the threads alone, 2 / 4 / 8 |
| --- | --: | --: | --: | --: | --- |
| 100 counters | 56 | 223 | 473 | 640 | 0.3 / 0.9 / 0.9 |
| 1,000 counters | 393 | 733 | 762 | 925 | 0.6 / 0.6 / 0.4 |
| Pipeline, 1,000 stages | 325 | 288 | 433 | 705 | 0.4 / 0.3 / 0.2 |
| Pipeline, 5,000 stages | 1,322 | 877 | 627 | 765 | 1.3 / 1.5 / 1.2 |
| 1,000 mixers | 12,133 | 5,466 | 2,489 | 1,806 | 1.9 / 2.7 / 3.3 |

The threads were forced on here (`VL_THREADS_SERIAL_COST=0`), but for the mixers.
Left alone, Verilator runs every design but the mixers on one thread, whatever
`--threads` says. For the three smallest that is right; the pipeline of 5,000
would have gained. The last column compares with the same generated code on one
thread, since `--threads` also changes the code: that alone makes the mixers
1.2 to 2.1 times as fast.

So sharing out pays from about a microsecond of work on, and the gain on four
threads, where there is one, is 1.5 to 2.7. Our prototype had 1.7 to 2.7 on
designs of the same shape, on another machine. Verilator does not scale better
here; it starts from less.

| One thread, nanoseconds a clock cycle | Verilator | Siox |
| --- | --: | --: |
| 1,000 counters | 393 | 6,300 |
| Pipeline, 1,000 stages | 325 | 22,100 |
| 1,000 mixers | 12,133 | 125,500 |

The two do not do the same work. Verilator has two values a bit where Siox has
nine, no delta cycles, and was compiled for this very processor. Still, eight
times faster on eight cores would leave Siox behind one thread of it.

With a VCD, 2,000 clock cycles:

| Verilator, microseconds a clock cycle | 1 | 2 | 4 | 8 |
| --- | --: | --: | --: | --: |
| 1,000 counters | 6.0 | 6.3 | 5.6 | 5.8 |
| Pipeline, 1,000 stages | 10.1 | 10.3 | 9.1 | 9.3 |
| Pipeline, 5,000 stages | 53.7 | 51.7 | 44.1 | 39.0 |

It cuts the signals into a piece for each thread, which formats into a buffer of
its own; the buffers are written in order. (The file has the changes of a time in
another order than with one thread; their documentation says it is the same.)
All cores are busy for a gain of 1.4 at most. On one thread it writes 1,000
counters, 20 kB a cycle, in 6 µs. Siox needs about 65 µs for 24 kB: more than
half of its time is in `fprintf` and `fputc`, a call for each bit.

### What follows for Siox

| Verilator | Here |
| --- | --- |
| One order for the whole design, no delta cycles | **No.** A process sees the values of the last delta cycle, as in VHDL. HOUSERULES section 10. |
| Tasks fixed when compiled, by who talks to whom | **Yes, as clusters**: 64 processes that share signals, a word of the ready set. Step (c). |
| Data laid out by user, on cache lines | **Yes.** The signals a cluster writes lie together. Step (c). |
| The limit is a cost, not a number of tasks | **Yes.** A cost for each cluster, from its instructions. Step (c). |
| A word of progress for each thread | **Yes**, in place of a counter all threads add to. Step (c). |
| Waiting only for the tasks one needs | **Not at first.** A lane could publish once the lanes that read its signals have run, without the first join. It changes no result, but it needs the lists of those lanes, and nothing measured it. |
| The number of threads fixed when compiled | **No.** Clusters are dealt out when the test starts, so one executable takes any `--threads`. |
| `$display` at the end, code running on after `$stop` | **No.** The same bytes with any number of threads. |
| `pure` C functions on any thread | Only what the compiler knows to be pure. Verilator believes the declaration; a wrong one is a race. |
| Testbench on one thread | As here. |
| VCD formatted on all threads | **No**, not for 1.4 times at most. Its way of formatting on one thread: **yes**, first of all. |

## The design

```mermaid
flowchart TD
    R["Ready set of this delta cycle"] --> P["Pool: hardware processes,<br/>a lane for each thread"]
    P --> J1(("all done"))
    J1 --> S["One thread: serial processes<br/>by number, then the lanes' delayed writes"]
    S --> E["Due events"]
    E --> C["Pool: each lane publishes<br/>what it staged"]
    C --> J2(("all done"))
    J2 --> W["One thread: wiring,<br/>variables of the test"]
    W --> K["Pool: each lane wakes<br/>the waiters of its changes"]
    K --> J3(("all done"))
    J3 --> N["One thread: awaited conditions,<br/>join the ready sets, waveform, time"]
    N --> R
```

A **lane** is what one thread needs to itself: its staged list, its change
list, its failure latches, its current process and suspension, its delayed
writes, its next ready set.

**Which process may leave the main thread.** Decided when the design is
compiled, from the Process IR, and written into a table beside the activations:

1. Processes of a test, and processes that reach a runtime service other than
   `after`, or `extern "C"`: **serial**. So is what the compiler does not know.
2. A signal that several processes write, or signals that hold one value
   together (`value_groups`), join their writers in one **group**
   (`Design::written_signals`). A group runs in one lane, so no two threads
   stage the same signal.
3. All others are free.

Two processes of an entity that write different signals are free; an array
whose elements 1,000 processes write is one group, and that design stays on one
thread. The check is on what is written, not on the bits, until something calls
for more.

### Step (a): the state of a run behind a pointer

*What.* Every mutable global of the emitted design becomes a field of one struct,
`%sx.run`. The object exports its size and its first value. A thread-local
pointer, `sx_run`, says which run a thread works on; a function that touches
state reads it once at its start. The runtime's own globals go into a struct of
their own beside it.

*How.* One pass over the finished module, not a change to each place that emits
a load: collect the globals that are not constant, lay them out, replace each
use in a function by an address from the pointer. It runs after
`promote_activation_locals`, which looks at the uses of the globals, and after
the passes for the whole module in `split.rs`, which drop state nobody reads:
`globalopt` can do that for a global, not for a field.

| | |
| --- | --- |
| Files | new `src/llvm/run_state.rs`; its call in `src/llvm/aot.rs` before the split; `split.rs` (one external name in place of each exported global); `runtime/process.c`, `process.h`, `wave.c` |
| ABI | 29: `sx_run`, `sx_run_size`, `sx_run_initial`; the change list is found through the run. The entry keeps its two parameters. |
| Accepted when | corpus output and waveforms are the same bytes, two runs of one object in one process do not see each other, and the cost is as below |
| Risk | Speed of short cycles. State that LLVM saw whole in one unit is now a field it must assume others write. `-g` names globals by address: such a build keeps them, and one run. |

Measured with the IR rewritten that way, against today's:

| Design | Rewritten as emitted | Rewritten after the whole-module passes |
| --- | --: | --: |
| 1,000 counters | 0% | -1% |
| 10,000 counters | +3% | |
| 1,000 mixers | +2% | 0% |
| Pipeline, 1,000 stages | -1 to 0% | -1% |
| Pipeline, 5,000 stages | 0% | |
| Chain of 256 | +6 to 8% | +6% |
| Wide test | +1 to 8% (5% more instructions) | |

A second pair of runs gave the ranges. The chain pays most: its cycles are short
and wait for each other, so one more load on the way is seen.

*Meets.* Signal aliases: an alias has no field of its own, so nothing changes.
Shared entries: they already find a signal by its offset (`sx.signal.offset`),
to which the pointer is added. Compiled libraries: their machine code (step 7 of
`compiled-libraries.md`) cannot know the address of `cur`, so it needs this or
something like it; the two should agree on one form before either is built.
A second instance of a Siox block inside another simulator (`docs/co-simulation.md` of
siox-paper) waits for the same step.

### Step (b): lanes, still on one thread

*What.* What a process leaves behind outside its signals goes into the lane it
runs in, and is put in order afterwards:

| Effect | In the lane | Put in order |
| --- | --- | --- |
| Staged signals | list and count | lanes commit their own; the order cannot be seen, since the message of the delta limit sorts by signal and a waveform goes by descriptor |
| A failed check | the latches and the process number | the lowest number is reported |
| `after` | the arguments of `sx_runtime_schedule`, the value copied | replayed by process number; `sx_sequence` and the rejection of earlier writes happen there, as today |

Everything else stays on the serial lane, which is the main thread and runs its
processes by number after the others are done. It cannot matter that they run
later: they read committed signals. Three rules keep it exact:

- If a hardware process failed, the serial lane runs only the processes with a
  lower number. Today those after it do not run, so they do not print.
- If a serial process fails, a hardware failure counts only if its number is lower.
- Delayed writes of serial processes and of lanes are replayed as one sequence.

| | |
| --- | --- |
| Files | `src/llvm/emit.rs` (lists), `src/llvm/process/state.rs` and `checks.rs` (latches), `metadata.rs` (the table of serial processes and groups), `runtime/process.c` |
| ABI | 30: a lane pointer beside the run, the table, the lane's layout |
| Accepted when | with one thread and the ready set cut into 1, 2, 3 and 7 lanes that run one after the other, in both directions, everything is the same bytes |
| Risk | An effect missed in the table above. The run in reverse is what finds it, with no thread involved. |

Cost on one thread, measured with the lists and latches thread-local: 0 to 3%,
6 to 8% for the chain, and between -3 and 6% for the wide test in two runs.

### Step (c): the pool

*What.* `--threads N` starts N - 1 threads. Three things are taken from Verilator:

- **Clusters.** When the design is compiled, the hardware processes are numbered so
  that those which share signals are neighbours: a register, the logic behind it,
  the next register. 64 of them are a word of the ready set, and that word is
  what a thread is given. Groups stay within a cluster, or make a larger one. When
  a test starts the clusters are dealt out, neighbours together and about the
  same cost each, and stay where they are: a process finds its signals in its
  core's cache in every cycle. Cutting the ready set anew each time, as the
  prototype did, moves them about.
- **Layout.** The signals a cluster writes lie together in `sx.state`, and those of
  two threads never on one cache line.
- **Cost.** A table has the estimated cost of each cluster. The sum over the words
  of the ready set that are not empty decides whether the cycle is shared out,
  and only between the threads that have something to do.

Each thread has a word of progress on a cache line of its own, which it alone
writes; the main thread waits for each in turn. Workers wait spinning for a
short time and then sleep. They never advance time, select tests, or touch a
file.

The new numbers change which of two failures of one delta cycle is reported, and
the order in which hardware calls `extern "C"`; VHDL leaves both open. They are
the same for every number of threads, one included, so the output is too.

| | |
| --- | --- |
| Files | the numbering and the costs in `src/llvm/process/metadata.rs`, the layout in `src/llvm/emit.rs`; `runtime/process.c`, `runtime/main.c` (the option), `src/driver/build.rs` and `build.rs` (`-lpthread`) |
| ABI | none |
| Accepted when | the mirror suite and the corpus are the same bytes under 1, 2, 4 and 8 threads; the thread sanitizer is silent; 100 counters are not slower with `--threads 4` than without; the numbering and layout make no design slower on one thread |
| Risk | On its own it gains 1.1 to 1.35 times and is slower for small sets. It should not be released without (d). What the clusters add to the prototype's gain is not measured: that is the first thing to try. |

### Step (d): commit and wake-up in the lanes

*What.* The lanes publish what they staged, then wake the waiters of what they
changed into a ready set of their own. What stays with one thread: the wiring
(its order is fixed), the variables of tests, awaited conditions (they write
the record of a process), joining the sets, which is an `or` of a word for each
64 processes. The `event` flags a lane set are taken back by the same lane in the
next commit, also when that cycle is too small to be shared out.

| | |
| --- | --- |
| Files | `src/llvm/emit.rs` and `emit/wiring.rs` (a commit in two parts: the signals of a lane, then the rest), `runtime/process.c` |
| ABI | 31: `sx_process_commit` becomes `sx_process_publish(lane)` and `sx_process_carry()` |
| Accepted when | as (c); 1,000 mixers are at least twice as fast on four cores |
| Risk | A design with much wiring gains less: its part stays serial. How much that is in a large design is not measured. |

Together the prototype has (b), (c) and (d) for processes without groups,
delayed writes or failures. It is about 60 lines of C and says the approach
works, not that the rest is easy.

### Ownership and ABI migration

A run owns the signals, the variables, the locals, the events and time. A lane
owns its lists until the join. The main thread owns the output, the files, the
random generator, strings and the waveform. The design's tables are constant
and belong to nobody. An object of another ABI is refused, as today.

`bitpack` stays with one thread: signals share words there. `-g` stays with one
thread as well: the debugger's copies are one for the design, and stepping
through a delta cycle on several threads helps nobody. `--threads` above 1 is
an error for both, with a message that says why.

## A channel between testbench processes

Decided by the owner (2026-11-29): a channel, as SystemVerilog's `mailbox` and
Rust's `mpsc`, is designed here. One process does `tx.send(v)`, which never
waits, and another waits for `rx.recv()`. Two processes on two threads may use it
in one delta cycle, so the order of what arrives must be the serial order: a send
is an ordered effect, merged like the others above. Testbench only.

With the steps above the processes of a test stay on the serial lane, so a
channel is a queue that they use one after the other, and its order is that of
the processes. If the processes of a test ever run in lanes, a send goes into
the lane as a delayed write does. When a waiting `recv` goes on, in the same
delta cycle or in the next, is to be decided with the channel.

## Configuration

Today:

```bash
sioxc --test design.siox --out design-tests
./design-tests --list
./design-tests module::Test -o trace.vcd
```

Proposed, **not implemented**:

```bash
./design-tests --threads 1 module::Test -o single.vcd
./design-tests --threads 8 module::Test -o parallel.vcd
```

The default is one thread. `N` counts all threads that run processes, the main
one included. Zero and what is not a number are errors. A small ready set uses
fewer. No automatic choice, no pinning to cores, no work stealing until a
measurement asks for them. It is an option of the test executable: the compiler
does not run tests, and there is no configuration file.

## Determinism and VHDL

What threads must not change, and why they do not:

| | Kept by |
| --- | --- |
| Delta cycles: what runs in which, and what it sees | One join before the commit, one after it. No process sees a staged value. |
| The value of a signal several processes drive | Each driver is staged by itself and resolved by the wiring, on one thread. |
| Events of one time | Numbered when replayed, by process, not when they arrive. |
| Messages, prints, the random sequence | The serial lane, by process number. |
| Which failure is reported | The lowest process number. |
| Waveforms | Sampled by one thread when the design has settled. |

It is shown by:

1. **The mirror suite** (`tests/vhdl_mirror.rs`, 612 tests with twins that NVC
   ran) under `--threads 1`, `2` and `4`, each 20 times. Its designs are small
   and would never leave one thread, so an option for tests, not in `--help`,
   sets the size from which a ready set is shared out to 1.
2. **The corpus**, output and waveforms, the same way, and
   `scripts/compare-vhdl.py`.
3. **Large generated designs**, those measured here, compared by waveform.
4. **Programs made to go wrong**: 128 processes that write a bit each of one
   signal; two processes that fail in one delta cycle, in both orders; a
   process of the test that prints beside a hardware process that fails, with
   the lower and with the higher number; writes `after` the same time from
   several processes, some of which reject earlier ones; `stop()` beside other
   processes; `extern "C"` that counts its calls; an `await … for` met in the
   cycle its time runs out.
5. **The thread sanitizer.** Repeating a run does not prove that there is no
   race. It needs `process.c` compiled with `-fsanitize=thread`, and the
   emitted functions marked `sanitize_thread` and put through LLVM's `tsan`
   pass before code generation. Tried with the prototype on four threads:
   1,000 counters give no report in either form, and the 128 processes that
   write one signal give 399. So it finds what it should and nothing else. A
   debug option of the compiler that adds the attribute and the pass is all
   that is missing.

## Alternatives

**One thread for each test.** 249 of the 260 corpus programs with a test have
exactly one, so there is nothing to win there; a suite of long tests is a
different matter. It is much simpler than threads within a test, and does not
need step (a): `--jobs N` can `fork` once for each test. The child has its own
copy of every global, writes its output to a pipe, and the parent prints the
outputs in the order of the tests. Two things are in the way. A waveform file
holds all tests, one after the other in time. And two tests may use the same
file. With step (a) the
same works with threads in one process, which only matters where there is no
`fork`. Today it can be had by starting the executable several times with a
filter each.

**Regions with a lookahead.** Cut the design into regions, one for each thread,
which run on their own and exchange signals only where they touch. This is how
parallel discrete event simulators work. It gets rid of most joins. But the
lookahead is how far a region can run without hearing from the others, and
between two regions on one clock with VHDL's delta cycles it is one delta cycle:
they would join as often as here. What is left of it is in step (c): the lanes
are chosen by who talks to whom.

**Verilator's plan of tasks.** It meets once in an evaluation because the order of
the whole evaluation is fixed beforehand, which takes the delta cycles away.
That is ruled out (HOUSERULES section 10), and with it a plan longer than one
delta cycle. The parts that do not depend on it are taken over, above.

**Doing nothing.** Reasonable. The corpus has no design that would gain, the
kernel is still getting faster on one thread, and a waveform costs more than
everything threads could save. What it leaves undone is step (a), which compiled
libraries and co-simulation need for reasons of their own.

## Order of work

1. Outside this proposal, and worth more than any thread: format the waveform a
   word at a time into a buffer, as Verilator does. Then what one thread does in
   a delta cycle ([simulation-loop.md](simulation-loop.md)).
2. Step (a), when compiled machine code or co-simulation starts, whichever is first.
3. `--jobs N` with `fork`.
4. Steps (b), (c) and (d) when there is a real design with a thousand processes
   ready in a delta cycle and a run without a waveform that is too slow. (b)
   lands by itself; (c) and (d) are released together.

Each is a pull request with the measurements above repeated.

## Open questions for the owner

1. **Now or later?** Recommended: later for the threads, as in the order above.
   They make a large design twice as fast on four cores, and nobody has one yet.
2. **Hardware that calls `extern "C"`: always serial?** Recommended: yes, with
   no annotation to promise that a function is pure. Ten of the corpus's
   1,408 reactive processes call C at all, five of them only the math library,
   which the compiler can list as safe. Verilator trusts a `pure` in the source.
3. **`--jobs` and a waveform file?** Recommended: an error at first. One file
   for each test is the better answer, but it is a new behaviour of `-o`.
4. **Is one thread for `-g` and `bitpack` all right?** Recommended: yes.
5. **May the processes of a test run in lanes one day?** Recommended: not
   planned. The wide test spends 45% of its runs in them, but each may print,
   wait or fail, and the channel is simpler without it.
