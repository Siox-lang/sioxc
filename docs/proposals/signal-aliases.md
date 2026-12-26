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
   - A variable that an output drives and inputs read: the inputs are the
     output, and the variable only observes. Only where no process of the test
     writes the variable. A test that writes it puts its value on the inputs
     until the output next changes, and that must stay. Every way a test can
     write a variable has to be found first: an assignment, a call that writes
     its argument back, a foreign call.

   Expected for the second: the chain in a test as fast as in an entity.

3. **Array elements.** An array signal that is a bundle of wires is kept as
   one signal per element. A connection to `w[3]` is then a connection to a
   whole signal, which is shared as any other. See "Bundles of wires" below.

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
- **`q = r;`** between two signals. See the open question.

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
for reads and writes alike. A pass beside `share_connected_signals`, before it,
replaces each with the element's signal. No change to lowering itself.

Of the 108 arrays the corpus keeps as one signal, 34 are only named by a
constant index and would be split; 26 are assigned or copied whole, 20 are
indexed at run time, 17 are part of a group of signals and 5 are bound to a
variable of a test.

What is there to build on:

- An array whose leaves stay signals of their own exists already: an array of
  views or of directed fields (`storage::kept_apart`, `LayoutKind::Array`,
  signals named `down[2].valid`). Waveforms and the debugger show those from
  the leaf signals. `SourceLayout::spread` turns a packed layout into that
  form.
- `storage::stored_leaves` and `composite_field` say where an element's value
  and codes sit in its field, for cutting the array's first value apart.
- A waveform already names the elements `w[0]`, `w[1]`: only their identifiers
  change.
- Signals of the implementation are hidden from waveforms and the debugger by
  `Design::metavalue_temps`. The array's own signal, left without a reader,
  goes the same way.

To settle before code:

- **Names.** A waveform shows `w[3]` as it does now, a debugger shows `w` as an
  array, and the C interface finds `w` by name. The split signals are stored
  apart, so each of the three has to put them together again.
- **The array's own signal** has no value left. It is not stored, as an
  `inout` port's own signal is not.
- **Codes.** An element keeps its codes in its field today. A signal of its own
  keeps them in a companion.
- **What each item writes** (`ProceduralItem::writes` and `parts`) and what
  wakes each process name the elements after the split.
- **Order.** The values of a build keep their order; only which exist changes.

Measured first, quietly: the wire array chains above, and a memory with a
run-time index, which must not change.

## What each step must keep

- Every name in a VCD, in the debugger and in the design ABI, with its own
  type and labels.
- A port with a range of its own keeps its check and its message.
- A signal with several drivers is resolved as before.
- A shared port starts with the value of its source. A declared value is no
  event at time zero (#1073).
- The order of wiring within a commit (`src/ir/wiring.rs`), where a connection
  stays.

Tests per step: the corpus with waveforms compared against the compiler before
the step, a test in `tests/` that counts the signals and wiring processes of a
small design in the IR, and one that runs it.

## Open question

`q = r;` in an entity copies a whole signal after one delta, as `q <= r;` does
in VHDL. As an alias `q` would change together with `r`. A clock that is
passed on this way would reach its registers one delta sooner, which can change
what they sample. It can be an alias only where nothing can tell: no reader of
`q` that also depends on something else changing in those deltas. That needs an
analysis of every reader and is left out until the owner decides it is wanted.
