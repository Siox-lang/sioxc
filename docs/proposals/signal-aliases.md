# Signal aliases

Status: **in progress** (owner, 2026-12-25). Step 1 and the first half of step 2
are implemented (#1076). Step 3 is being implemented.

Two names that always hold the same value at the same moment are one signal. The
simulator keeps one copy, commits it once and wakes its readers once. Whatever
can be such an alias becomes one. NVC and GHDL do this for ports ("collapsed"
ports); this proposal makes it the rule for every connection that qualifies.

## The rule

A connection is an alias when all of these hold:

1. **No delta.** The language gives both names the new value in the same
   update. A port association does (IEEE 1076, 14.7.3). A concurrent assignment
   `q = r;` does not: `q` changes one delta after `r`, and a design can see
   that, so it stays a process.
2. **Nothing to compute.** The value is carried over as it is stored: no
   conversion, no resolution with other drivers, no table.
3. **Nothing to check.** The target has no range of its own that the source
   does not have.
4. **One writer.** Nothing else writes the target.

An alias changes how a design runs, never what it does. Every name stays: a
waveform, a debugger and the design ABI find the value of a name where
`Design::stored` says. `'event` and `'old` of both names are those of the one
signal, as they are in VHDL for a port and its actual.

## What is there today

`share_connected_signals` (`src/ir/ports.rs`) already makes a port its actual
when the connection copies one whole signal to another of the same type, the
port has no other writer, and both or neither have a companion for the codes
of metavalues. Over the 271 programs of the corpus it removes 121 connections.
148 are left:

| Left | Count | Why it is not shared |
| --- | --: | --- |
| A constant on a port | 37 | Runs once at the start. No cost after. |
| An element of an array, to or from a port | 52 | The array is one signal. |
| A field of a struct, to or from a port | 18 | To be looked at (step 5). |
| Source has codes, port has none yet | 13 | The port gets them later in lowering. |
| Port has a second writer | 11 | A test variable between an output and an input. |
| Resolved, converted or computed | 17 | Not an alias (rules 2 and 3). |

A test's own variables are not signals. A variable that several ports read is
bound to each of them, and each port keeps a signal of its own: 40 such extra
bindings in the corpus.

## What it costs

Measured on `perf/delta-cost` (adbd52f3), nanoseconds per step, best of 7.

| Design | Instances in the test | Instances in an entity |
| --- | --: | --: |
| One input to 100 adders, per adder | 17.1 | 29.7 |
| One input to 1,000 adders, per adder | 20.0 | 36.0 |
| 100 counters on one clock, per counter | 49.5 | 44.9 |
| Chain of 16 adders, whole chain | 512 | 343 |

| Chain through a wire array `w[i]` to `w[i+1]` | Whole chain | Per stage |
| --- | --: | --: |
| 16 stages, signals of their own (above) | 283 | 18 |
| 16 stages, wire array | 3,100 | 194 |
| 64 stages, wire array | 33,000 | 516 |
| A memory of 64 bytes, one write and one read per clock cycle | 223 | |

Measured on e562bdcb with nothing else running. Every stage wakes for every
element and writes its own element back into the whole, so the cost grows with
the square of the length. The memory is the case that must not change.

- **Adders in an entity** are slower than in the test: the entity's input has
  codes, the adders' ports do not have theirs yet, so 100 copies run per step.
- **Chain in the test**: each link is a test variable an output drives and an
  input reads. The input keeps its copy because the variable counts as a
  second writer.
- **Counters**: the clock is staged and committed once per counter and edge.

## Steps

Each step is a pull request of its own, with its measurement and tests.

1. **Codes.** Done. A port without a companion that copies a signal with one
   is that signal, companion included. Where the port has one and the source
   has none, the port stays as it is. One input to 100 adders in an entity:
   29.7 to 14.5 ns per adder; to 1,000: 36.2 to 18.0. The chain of 16 in an
   entity: 343 to 283 ns.

2. **Test variables.**
   - Done. The input ports one variable drives, with the same part of it and
     the same type and range, are one signal. The variable is bound to it
     once. 100 counters in a test: 49.5 to 44.2 ns per counter; 100 adders:
     17.1 to 14.6. Both are now as fast as in an entity.
   - Done. A variable that an output drives and inputs read only observes
     where no process writes it: its bindings to the inputs go, and the
     connection from the output to each input is shared as any other. A chain
     of 16 adders linked through variables of the test: 512 to 280 ns, as in
     an entity. A test that writes such a variable puts its value on the
     inputs until the output next changes, so there nothing changes. A
     variable counts as written where a process assigns it after the
     declarations, or hands it, or anything computed from it, to a call or to
     the runtime other than to print or check it (`ports::written_storages`):
     more than can write it, never less.
   - With it, a port that has codes is shared with a source that has none
     yet, the reverse of step 1: the source takes the port's companion.

3. **Array elements.** Done for arrays of vectors and of structs in a test
   (`src/ir/bundles.rs`). An array signal that is a bundle of wires is a
   signal per element, or per field of a struct element. A connection to
   `w[3]` is then a connection to a whole signal, or of a struct's signals to
   a struct's, which is shared as any other. Measured on the chains above: 16
   stages 3,100 to 286 ns, 64 stages 33,000 to 1,105 ns (17 per stage); the
   memory compiles to the same LLVM text as before. Of the corpus, 32 arrays
   in 14 programs are split; every output and every waveform is as it was.
   An array handed whole to a port (`.a = w`) is connected element by
   element where both sides are such bundles: 16 stages over arrays of 16
   elements 3,292 to 428 ns, over arrays of 4 elements 472 to 350 ns. What
   is left is under "Bundles of wires" below.

4. **Outputs a test observes.** Measured, and dropped. With 1,000 counters the
   copies into the test's variables do not show in the profile: of about 600
   instructions per counter and clock cycle, 250 are the scheduler, 140 the
   commit of four staged signals and 130 the wake-ups.

5. **Fields.** Looked at: a struct signal is a signal per leaf already. The
   18 connections left are fields of the elements of an array of structs
   (`let wires: [Bus; 3]`), which is one signal. They are part of step 3.

Not planned:

- **Constants on ports.** They cost nothing once the simulation runs. Folding
  them into the readers is an optimization of its own.
- **`q = r;`** between two signals. Decided against, below.

## Bundles of wires

Packed storage (owner, 2026-12-17) keeps an array of vectors or structs as one
signal, each element in a field with its codes. That is right for a memory: one
signal, and an index at run time is a shift. It is wrong for
`let w: [unsigned<8>; 65]` between generated instances, where every element is
a wire of its own: a change of one element is a change of the whole, wakes
every reader of any element, and each writer rewrites the whole.

So an array signal is split when the design only ever names it

- by a constant index (`w[3]`, `w[i]` in a generate loop, `w[2].valid`), to
  read or to write, or
- whole in a port connection that meets an array port element by element.

It stays one signal when anything else names it: an index computed at run
time, also inside a function the array is passed to; `for e in w`; `swap`; a
slice of elements; `w::event` or `w::old` of the whole; the whole assigned or
compared; an array inside a struct or a payload enum; a test's variable bound
to it. The decision is made over the whole design after calls are expanded.

In the lowered design an element is `Index { base: Signal(w), index: Number }`
for reads and writes alike. `split_wire_bundles` runs before
`share_connected_signals` and replaces each with the element's signal. Lowering
itself is unchanged, and the values of a build keep their order.

How it is built:

- An element's signal is named `w[3]`, and that of a field `w[3].valid`, as
  the leaves of an array of views are (`storage::kept_apart`). It is made as
  lowering makes a signal of that kind, and starts with what the array's first
  value had there. `w[3].valid` (`Field` of the `Index`) names the field's
  signal, `w[3]` all of the element's.
- A connection of a struct to a struct is one assignment of a group of signals
  to a group. `ports::copy` takes it as the pairs it is, and shares it where
  every pair can be. Its codes are a companion: from the start where they do not start
  clean, otherwise when `settle_procedural_companions` finds a writer.
- A connection of a whole array to another that is stored like it, leaf for
  leaf (`bundles::link`), names every element of both. The two are taken
  apart together or not at all, so one that meets a memory through any
  number of ports stays whole with it. The connection becomes one
  assignment of all the leaves of one to all of the other, by position:
  the two may count their elements differently (`[T; 3..0]` on `[T; 4]`).
  `ports::copy` shares it as it does a struct's. The item of the connection
  writes the elements its process assigns.
- A constant index is a signed word: `w[-2]` names an element too.
- The array's layout becomes `LayoutKind::Array`, so a waveform names the
  elements `w[0]`, `w[1]` as it did; only their identifiers change.
- An item that drove bits of the array (`ProceduralItem::parts`) drives the
  elements those bits are; one that clocked it registers the elements its
  process assigns. What wakes a process is found again from what it reads.
- The array's own signal is left without a reader or a writer, renamed
  `w$packed` and hidden as a signal of the implementation
  (`Design::metavalue_temps`).

Of the 108 arrays the corpus keeps as one signal, 34 are only named by a
constant index; 26 are assigned or copied whole, 20 are indexed at run time,
17 are part of a group of signals and 5 are bound to a variable of a test.

What is left:

- **A whole array on a port from a variable of a test** (`let w: [T; 4]` in
  the test itself, bound to a port) stays one signal: the variable is bound
  to the port as a whole.
- **A design built as an object** is not split: `sx_set` and `sx_read` name a
  signal by its number, which the outside holds. A test has no outside.
- **The array's own signal** is still stored, though nothing reads it.
  Dropping it means numbering the signals again.
- **The debugger** lists the elements as `w[0]`, `w[1]`, each a variable, as
  it does for an array of views, and no longer one array `w`. One variable
  over signals stored apart needs a location in pieces, which the LLVM C
  interface does not build for a global.

## What each step must keep

- Every name in a VCD and in the design ABI, with its own type and labels.
  In the debugger too, except the elements of a split array (above).
- A port with a range of its own keeps its check and its message.
- A signal with several drivers is resolved as before.
- A shared port starts with the value of its source. A declared value is no
  event at time zero (#1073).
- The order of wiring within a commit (`src/ir/wiring.rs`), where a connection
  stays.

Tests per step: the corpus with waveforms compared against the compiler before
the step, a test in `tests/` that counts the signals and wiring processes of a
small design in the IR, and one that runs it.

## Decided: `q = r;` is no alias

`q = r;` in an entity copies a whole signal after one delta, as `q <= r;` does
in VHDL. As an alias `q` would change together with `r`: a clock that is
passed on this way would reach its registers one delta sooner, which can change
what they sample. The owner decided on 2026-12-26 that VHDL stays the mirror
and its logic is not deviated from, so the assignment keeps its delta.

What it costs, for the work on the simulation loop: in a chain of 16 adders a
copy in each stage adds 13 to 27 ns to the stage's 19, and 353 of the 1,476
reactive processes of the corpus are such copies (352 of them between two
signals of one type). The processes themselves are a tenth of that chain's
instructions; committing is 38%, the scheduler's loop 31% and waking 10%. The
copy gets cheaper as the kernel does, not by being removed.
