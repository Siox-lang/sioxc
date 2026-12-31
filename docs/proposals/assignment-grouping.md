# Running assignments as one group

Status: **written** (2026-12-31), all four steps. "What it gains" was measured beforehand on
designs grouped by hand; what came of it is under each step. The open questions are left.

`q = r + 7;` and `o = q xor 3;` are two processes. When `r` changes, the first
runs and `q` is published, which wakes the second, and `o` is published: two
delta cycles, two runs, two rounds of publishing and waking. Mostly nobody looks
at `q` or `o` between the two. This proposal runs such assignments as one block,
in the order of the data, and publishes nothing nobody waits for.

It is what Verilator does with a whole design ([multiprocess.md](multiprocess.md),
"How Verilator does it"). Here it is done only where the compiler can prove that
no process can tell.

## Decision

- **Group assignments across delta cycles only under the rule below.** Whatever
  the rule cannot decide stays as it is.
- **The gain is in not publishing, not in the grouping.** Logic of 8 steps gets
  1.4 times as fast when its assignments are one process, and 3.0 times
  when the signals between them are not published either. So both are built, or
  neither is worth it.
- **First the clocked processes of one delta cycle** (step 1). That needs no
  rule, moves no delta cycle and stands on its own.
- **Decided by the owner (2026-12-31):** section 10 of HOUSERULES keeps every delta
  cycle *that a process can observe*; others may go. And a debugger still steps
  through each assignment of a group.

## What goes wrong without a rule

```siox
a = d + 1;
b = a + 1;
process { if clk.rising() { r = b; } }
```

and a test that changes `clk` one delta cycle after `d`:

```siox
d = 10; await 0ns; clk = '1';
```

| Delta cycle | As written | `a` and `b` in one |
| --- | --- | --- |
| 1 | `d` is 10 | `d` is 10 |
| 2 | `a` is 11, `clk` rises; `r` reads the old `b` | `b` is 12, `clk` rises; `r` reads the new `b` |
| 3 | `b` is 12, `r` is **2** | `r` is **12** |

Siox and NVC both give 2 for the first and 12 for the second. In a circuit this
is a hold violation: the data overtakes the clock. A clock that passes a gate, or a
clock divided by a register, arrives late in the same way.

## The rule

Time does not matter, only the delta cycles within one moment of it. Number them
from 0, the one in which the time has just advanced.

### When a signal can change, and when it is looked at

The compiler computes for each signal the first and the last delta cycle in
which it can change:

| Written by | Changes in |
| --- | --- |
| A test, after `await` of a constant time above zero | 1 |
| A delayed write (`after`) | 0 |
| A process that wakes on signals | one after any of those can change |
| A connection (it takes no delta cycle) | when its source can |
| A test, after `await` of zero, of a time not known, or after a settle | any |

These are the least numbers that satisfy the table, found by repeating it until
nothing changes. What feeds itself never settles; past a limit it counts as
"any". When a process looks is known the same way: when what it waits for can
change.

### Which assignments may be grouped

An assignment, or a process that is one in effect, is a **candidate** if it

- wakes on everything it reads, and reads no `.old` or `.event`;
- is the only one to write its target, and does not read it;
- writes without a delay, and does not wait;
- writes all of its target on every path: one that may leave it as it was, as a latch does,
  is no function of what it reads;
- is in no loop of assignments;
- cannot fail, and calls no C function (see below).

A candidate may be in a group if every process that reads its target is

- also in a group, or
- does **not wake on it**, does not ask for its `.old` or `.event`, and looks either **before** the grouped value can
  change or **after** the written one has settled.

A variable of the test that follows it keeps it apart too, and a test that calls a method of
an entity waits until all has settled, and has no groups: how many delta cycles that takes decides when it goes on.

"Before" is strictly before, by the earliest delta cycle the *grouped* value can
change in, which is one after the sources of its group. If one reader does not
pass, the assignment is not grouped, and what feeds it is looked at again. This
repeats until nothing more drops out.

In terms of hardware: follow a signal through the logic. If it only ends at the
data inputs of registers whose clock is not later than the data, nothing sees it
on the way.

| It ends at | Grouped | Why |
| --- | --- | --- |
| The data of a register, on a plain clock | Yes | Sampled before it changes |
| A clock, a gated clock | No | A process wakes on it |
| An asynchronous reset | No | A process wakes on it |
| The data of a register whose clock comes late | No | May be sampled in between |
| A test that wakes on it, or reads it after `await 0ns` | No | Looks in between |
| A test that reads it after `await 1ns` | Yes | Looks before anything moves |
| A waveform | Yes | Records only what a moment ends with |

### Why the result is the same

A group runs when one of its sources changes and computes every target from the
sources as they are then. A source may change again a delta cycle later; the group
runs again. After the last change its targets are what the separate processes
would have ended with, since each is a function of what it reads and nothing
else. A reader that looks before the first change sees the values of the moment
before, in both. One that looks after the last sees the final ones, in both. A
reader in between is what the rule excludes. No process outside the group wakes on
a target, so none runs in another delta cycle than before.

### What can fail

Before it settles a signal can have a value it never ends with: an index out of
its range, a zero to divide by, an overflow of an `integer`. In VHDL that stops
the simulation, although the value was there for one delta cycle only. A group
skips such values, and the test would pass. So an expression that can fail is no
candidate, unless the compiler knows that it cannot. The number of delta cycles
before a test counts as endless (`--stop-delta`) is no concern: a group is finite.

### The first moment

At time zero every process runs once, also where nothing changed, and clocks get
their first value in the same delta cycles as the logic behind them. The processes
as written stay in the program and run that moment. The groups take over when time
first advances. This costs code size (see Open questions).

## How often it applies

Counted over the corpus (308 files that compile as tests) and the mirror suite:

| | Corpus | Mirror suite |
| --- | --: | --: |
| Assignments that are candidates but for failing | 1,251 | 655 |
| Pass the rule | 1,219 (97%) | 214 (33%) |
| Pass it and cannot fail, by a rough test | 1,054 (84%) | 193 (29%) |
| Of those that pass: read only by other assignments and connections | 759 | 208 |

The mirror suite is there to look between delta cycles, mostly with `await 0ns`; that
two thirds of it are refused is the rule at work. The corpus has small tests
rather than designs: a design with several clocks or gated ones will pass less
often. The analysis refused each of five designs written to be refused: a gated clock,
a test that waits for the output, one that reads after `await 0ns`, and two in which
the clock comes later than the data.

## What it gains

Grouped by hand in the source, 5,000 clock cycles, best of 15, one thread, Ryzen 7
9700X, main `de037fb6`. Nanoseconds a clock cycle:

| Design, 20 instances | As written | Clocked processes in one | And the logic in one | And nothing between published |
| --- | --: | --: | --: | --: |
| 50 registers with an assignment behind each | 17,800 | 13,300 | 12,300 | 3,400 |
| 10 registers with 8 assignments behind each | 16,600 | | 11,800 | 5,600 |

In the last column the values between are variables, or part of the expression of
the next register. A group must still store them for waveforms and for tests that
read them, so this is a bound and not a forecast.

When the logic is one process, publishing and waking still take 43% of the time in
the second design and 51% in the first. That is why the last step matters most.

It does not close the gap to Verilator, which is 10 to 70 times. Nine values a bit,
and clocked processes that still publish, remain.

## The design

```mermaid
flowchart LR
    A["Processes and connections"] --> B["When can each signal change,<br/>when is it looked at"]
    B --> C["Which assignments<br/>pass the rule"]
    C --> D["Groups: same sources,<br/>in the order of the data"]
    D --> E["One function a group"]
    A --> F["The processes as written:<br/>time zero, what is refused"]
```

A group becomes a process of the scheduler with a number after all others. It so runs
last in its delta cycle, when all who may look before it have done so, and can
store its targets directly. They are not staged, not compared one by one and wake
nobody; a flag for the group tells the waveform to look at them. A group that reads
targets of another comes after it.

Assignments are in one group when the same sources reach them. That way a change of
one register does not compute the logic of a thousand others. Within a group an
assignment is skipped if what it reads did not change, where that test is cheaper
than the assignment.

Which groups there are is decided after the connections are known, in
`src/ir/`, from the same facts as `wiring.rs`. It is a choice for the simulation
only: the IR that hardware is made from does not change.

### Step 1: processes that wake together (written)

*What.* Processes that wake on exactly the same signals, of any instance of a test, get
one entry that calls each of them (`src/llvm/process/together.rs`), up to 64. The
scheduler knows the first alone. They read what was published before and write staged
values, so none sees another and the delta cycle is the same. One that can fail, or
calls C, is left out: the order of the others cannot be told. Each keeps its own function,
and with it its lines in a debugger; the entry has a line for each call, so `next`
goes from one to the next. Each still tests the edge itself.

*Gain*, whole run, best of 11:

| Design | Before | After | |
| --- | --: | --: | --: |
| 1,000 counters, 2,000 clock cycles | 13.0 ms | 6.4 ms | 2.0 times |
| 1,000 counters in one array, 2,000 | 42.1 ms | 37.2 ms | 1.1 |
| Pipeline of 1,000 stages, 20,000 | 370 ms | 284 ms | 1.3 |
| 50 registers with an assignment behind each, 20 times, 5,000 | 89.3 ms | 68.7 ms | 1.3 |
| 10 registers with 8 assignments behind each, 20 times, 5,000 | 82.6 ms | 78.8 ms | 1.05 |

### Step 2: the analysis (written)

*What.* The rule (`src/ir/groups.rs`), with a listing (`--emit groups`) that says for each
assignment which group it is in, or which reader keeps it out. It changes no program.

*Tests.* Each line of the tables above, both ways (`tests/library/assignment_groups.rs`).

*Found.* In the corpus 1,074 assignments are in 519 groups, in the mirror suite 219 in 178.
In the corpus 102 are apart since they can fail and 18 since a process may see them, in the
mirror suite 186 and 221. Of the two designs above, the one with 8 assignments behind each register has 200
groups of 8. The other has 1,000 groups of one, since each assignment reads another
register. Groups by source gain nothing there: step 3 must also run together the groups whose
sources change at the same time.

### Steps 3 and 4: groups that publish nothing (written)

*What.* A group is an entry with a number after all processes (`src/llvm/process/grouped.rs`,
`src/llvm/emit/groups.rs`). It calls its members in the order of the data. In a `-g` build a
member is the process as written, and the group moves what it staged to its place. In others
a copy of the member stores it there at once (`src/llvm/direct.rs`). The next commit hears of a
target only if a connection carries it on or a waveform is written.

Groups whose sources are written by processes that wake on the same are one process of the
scheduler, up to 64. It runs those of them that have a source that changed. Groups of one gain
only by this, and by storing directly.

*Gain*, whole run, best of 11, against the same compiler with `--no-groups`:

| Design, 5,000 clock cycles | Before | After | |
| --- | --: | --: | --: |
| 10 registers with 8 assignments behind each, 20 times | 79.4 ms | 20.4 ms | 3.9 times |
| The same, clocked processes in one | 59.5 ms | 28.7 ms | 2.1 |
| 50 registers with an assignment behind each, 20 times | 68.5 ms | 45.0 ms | 1.5 |
| The same, clocked processes in one | 59.8 ms | 43.3 ms | 1.4 |
| Counters without logic behind them | 6.4 ms | 6.4 ms | 1.0 |

To be kept they had to bring 1.5 times on the first and the third. With a VCD written nothing is
gained: that costs more than the logic. Programs grow by 9% and 21% in the first and the third,
since the processes as written stay for the first moment.

*Found.* Two gaps in the rule, now closed above: a reader of `.old`, and a test that settles. In
the corpus 1,069 assignments are in 544 groups, in the mirror suite 217 in 179.

## How it is tested

- **The mirror suite** passes unchanged, in all pairs, with groups on and off.
- **New pairs with NVC** for every way a clock can be late: a gated clock, a divided
  one, `await 0ns` between data and clock, a clock through several instances, two
  clocks in one moment.
- **Both ways.** `scripts/test-groups.py` builds random small designs with groups and with
  `--no-groups`, and compares what they print and their waveforms. Each part of the rule broken
  on purpose is found by it within 400 designs. The corpus gives the same both ways too.
- **Waveforms** of the corpus are the same, byte for byte in VCD.

- **With a debugger**, as below (`scripts/test-gdb.sh`).

## In a debugger

A build with `-g` has the same groups. The assignments of a group run together, and
each keeps its own step:

- Each assignment has its own line entries (DWARF), its own scope, and the name of
  the process it was. A breakpoint on its line stops there, also when the line is in
  an entity with many instances.
- `next` goes from one assignment to the next in the order they run, which is the
  order of the data and not always that of the source.
- A target is stored before the next assignment begins, so after a step it shows the
  new value. Nothing is merged across assignments or moved out of its line in a `-g`
  build.
- An assignment that is skipped, since nothing it reads changed, is not stopped at. As
  written, it would not have run either.

A breakpoint on an assignment that is one line stops twice: where the group calls it, and in it.

What also differs: the steps of a group follow one another, where as written other
processes could run in between. *Tests:* the gdb test gets a group of three
assignments, with a breakpoint on each, a step through all and the value after each.

## Alternatives

**Order the whole design, as Verilator does.** The largest gain, and the wrong
result in the example above. Ruled out by section 10 of HOUSERULES.

**Keep the delta cycles and delay the result.** A group could publish as many delta
cycles later as the assignments would have taken. Any reader that looks at the
last value could then be allowed. But paths of different length make a target
change more than once, and those values would have to be computed too. The rule
allows 97% of the corpus without this.

**Let the user promise it.** An attribute on an entity. A wrong promise gives wrong
results without a message, and in the usual design the compiler can prove it.

**Only make publishing cheaper.** Goes on regardless
([simulation-loop.md](simulation-loop.md)); it helps what is not grouped too.

## Open questions

1. **How much code do both versions take?** Perhaps the processes as written can be
   called for time zero from the group's own code. Measured: 9 to 21% of the program.
2. **How large should a group be?** One with many sources computes too much when few
   of them change. To be measured with a design that is mostly idle.
3. **A period that is a variable** (`await half;`) counts as "any" unless it is known
   when compiled. Should a constant of the test be followed to its value? Proposed: yes.
4. **Compiled libraries.** A library compiled on its own does not know who reads its
   outputs. Groups would stay within it, with its ports published.
5. **Co-simulation** that changes or reads a signal in the middle of a moment would
   have to switch the groups off, or be refused for grouped signals.
