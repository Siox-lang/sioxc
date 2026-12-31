# Co-simulation with VHDL and Verilog, and the simulator interfaces

Status: **steps 2 to 7 are written** (2026-12-31): a Siox block runs in a VHDL
simulation on NVC and in a Verilog one on Icarus, and cocotb drives a Siox design
through VPI and through VHPI. What is left is step 8 and the open questions. The cocotb integration it leads to was deferred when the API work was closed (October 2026). The owner has
since said that VPI, VHPI and cocotb are still important (2026-12-31).

## Problem

A siox design can only run in its own executable, driven by its own `#[test]`
processes. Two things a hardware team needs are missing:

1. **Mixing languages.** Putting a siox block into a VHDL or Verilog design
   (or a VHDL/Verilog block into a siox design's verification) and simulating
   them together. Today the only foreign-HDL feature is the `extern entity`
   black box, which simulates nothing.
2. **Verification tools.** cocotb, Python models and existing C plugins drive
   a simulator through its standard C interface, which siox does not offer.

Both go through the same two IEEE interfaces, used in opposite directions:

- **VPI** (IEEE 1364 / IEEE 1800 §36–38), the Verilog/SystemVerilog interface;
- **VHPI** (IEEE 1076-2019 §17–23), the VHDL interface.

For (1) siox is a *client*: a siox block runs as a plugin inside a VHDL or
Verilog simulator and talks to the rest of the design through that
simulator's VPI or VHPI. For (2) siox is a *server*: its own executable
implements VPI and VHPI so tools can attach to it.

## Decision

One runtime refactor serves both, then the client direction first:

1. **A steppable runtime.** Split the test runner's loop into calls an outside
   scheduler can drive (start, apply inputs, settle, advance time, read
   outputs). The `--test` executable becomes one driver of it.
2. **Co-simulation (siox as client).** `sioxc` builds a siox top as a shared
   library plus a wrapper module/entity in Verilog and VHDL. The host
   simulator instantiates the wrapper like any other block; the library,
   loaded as the host's VPI or VHPI plugin, steps the siox runtime from the
   host's callbacks. VHDL first on **nvc**, Verilog second on **Icarus**.
3. **Simulator interfaces (siox as server).** The siox executable implements
   VPI, then VHPI, over the same runtime hooks; cocotb is the first client.

The interoperability boundary rules
([interoperability.md](https://github.com/Siox-lang/siox-paper/blob/main/docs/interoperability.md#foreign-hdls))
govern every value crossing: rule 1 for logic values (exact through VHPI,
`To_X01Z` into 4-state VPI), rule 11 for names.

No language change, no new Rust dependency, nothing generated per design
beyond tables and the wrapper text; `dlopen` and the plugin entry points are
libc and C.

## Hosts

What the host simulators offer decides the shape of the client side.

| Host | Interface | What it offers (checked) | Consequence |
| --- | --- | --- | --- |
| nvc 1.23 | VHPI | value-change, end-of-processes, next-time-step, after-delay and end-of-elaboration callbacks; `vhpi_put_value` deposit/force with propagate; port/signal iteration. **No** foreign architectures, **no** `vhpi_schedule_transaction` (source, `src/vhpi/vhpi-model.c`) | the siox block is an empty VHDL shell whose outputs the plugin deposits: no `inout` resolution, outputs one host delta after inputs |
| nvc 1.23 | VPI | system tasks only: no `vpi_register_cb`, `vpi_get_time` or `vpi_control`, `vpi_handle_by_name` missing (`src/vpi/vpi-model.c`) | not a Verilog host |
| Icarus Verilog | VPI | the standard callbacks and `vpi_put_value` cocotb relies on (to be confirmed in step 1) | the Verilog host |
| Questa, Riviera-PRO, Xcelium, VCS | VHPI/VPI | full standards, VHPI foreign architectures (Questa, likely Riviera) | later; with a foreign architecture siox outputs become real drivers |
| Verilator | VPI (limited) | cycle-based, own eval loop, VPI on `public` signals | separate integration, later |

nvc is the reference simulator already and runs VHDL with Verilog mixed in,
so an nvc design can contain VHDL, Verilog and, through this, siox.

## Part 1: the steppable runtime (shared)

`sx_runtime_run_test` is a loop over these calls of `runtime/process.c` (written):

```c
int sx_sim_start(uint32_t test);         /* reset, and get the test ready to run */
int sx_sim_settle(void);                 /* every delta cycle of the present time */
int sx_sim_next_due(uint64_t *time_fs);  /* earliest pending event, if any */
int sx_sim_advance(uint64_t time_fs);    /* set now, apply what is due then */
int sx_sim_finish(void);                 /* end the run, and how it went */
```

`advance` may stop between two events, where the host has something to do. Still to come, with
the ports of a design that is not a test:

```c
uint32_t sx_sim_port_count(void);               /* the root's ports, from a new table */
const sx_port *sx_sim_port(uint32_t index);     /* name, direction, width, kind, signal */
void     sx_sim_read(uint32_t signal, uint64_t *words, uint64_t *meta);
void     sx_sim_write(uint32_t signal, const uint64_t *words, const uint64_t *meta);
```

`sx_sim_write` needs one new design-object entry, `sx_deposit(signal, words,
meta)`, which stores a value into a signal and marks it changed so the next
commit propagates it as any write; it bumps the runtime ABI. The root's ports
need one new table (name, direction, signal, width, kind); the waveform tables
already carry names, scopes, widths, kinds, enum symbols and metavalue
companions.

**One run per library.** Emitted design state is object-owned globals
([multiprocess.md](multiprocess.md), "Ownership and ABI migration"), so one
loaded library holds one siox instance. The first version rejects a second
instance of the same wrapper with a clear error; several instances follow when
per-run design frames exist.

**Groups of assignments** ([assignment-grouping.md](assignment-grouping.md)) are proved safe for the
processes of the design. An outside tool that reads or writes between delta cycles is not one of
them, so a build for co-simulation or with the interfaces has none (`with_groups(false)`).

## Part 2: co-simulation (siox inside a host)

**Build.** `sioxc block.siox --emit cosim --top Top -o top.so` writes:

- `top.so`: the design object, the runtime and the bridge, which exports
  `vhpi_startup_routines` for VHPI and `vlog_startup_routines` for VPI;
- `top.vhd`: `entity Top is port (..); end;` and an architecture `siox` that is
  empty but for one signal, which the plugin fills;
- `top.v`: `module Top(..);`, which calls the library and assigns the outputs.

The compiler puts the block in a generated test whose signals are its ports
(`src/cosim.rs`). The host writes and reads those, so nothing after parsing
knows of a host. `src/ir/outside.rs` lists the ports, `runtime/outside.c` turns
their values into characters and back for any host, and `runtime/host_vhpi.c` is
the bridge for VHDL,
`runtime/host_vpi.c` the one for Verilog.

**Wrapper ports.** Flattened by rule 11 (`bus.valid` → `bus_valid`,
`down[2].ready` → `down_2_ready`, tuples by position: `pair_0`), with types:

| siox | VHDL | Verilog |
| --- | --- | --- |
| `Logic` / `Bit` | `std_logic` / `bit` | `wire` / `reg` 1 bit |
| `[Logic; N]`, `unsigned<N>`, `signed<N>` | `std_logic_vector`, `unsigned`, `signed` `(N-1 downto 0)` | `[N-1:0]` (`signed` for `signed`) |
| enum | its VHDL enumeration (generated in a package) | `[W-1:0]` of its discriminant |
| `integer` | `integer` when its range fits, else `signed(63 downto 0)` | `[63:0]` signed |
| `real` | `real` | `real` |

**The bridge for VHDL** shares the host's delta cycles, one for one. An earlier plan let
the block settle within one cycle of the host. The comparison with the same
block in VHDL showed that to be wrong: a register on a clock the block makes
read an input before it had changed.

1. At the start of the simulation find the one instance of the shell and its
   ports, and have a change of an input call back.
2. A change asks for a call at the end of the processes of that delta cycle
   (`vhpiCbEndOfProcesses`), once however many inputs change.
3. There, give the block all inputs and run one delta cycle of it
   (`sx_sim_step`). What it wrote to an output is deposited
   (`vhpiDepositPropagate`), so the host has it in its next delta cycle.
4. If the block has more to do in the next delta cycle, the bridge changes a
   signal of the shell. That makes the host have one, and calls back in it. (A
   callback after a delay of zero does not: nvc has none before the next delta
   cycle.)

The values the inputs have at the first call are what the block starts with, as
in VHDL's initialization: no event. A block has no delays of its own (E-P003),
so there are no timers.

**The bridge for Verilog** makes the block one that assigns with `<=`. An
earlier plan read the inputs once the simulator had settled
(`cbReadWriteSynch`). By then the registers of Verilog have changed, so a
register of the block read what the same edge had written. Now the module does
it in Verilog:

```verilog
always begin
  $siox_Top(clk, d, siox_next_q, siox_next_again);
  q <= siox_next_q;
  siox_again <= siox_next_again;
  @(siox_again or clk or d);
end
```

The process wakes with the edge, as a register does, and the call reads the
inputs and runs one delta cycle. Its outputs change with every other `<=`. If
the block has more to do, `siox_again` wakes the process after that.

`U`, `X`, `W` and `-` are `x` in Verilog, `L` is `0` and `H` is `1`. The other
way each has its own. A type without an unknown value takes `0` for `x` and
`z`. Two things stay as they are between the two languages: a race of `=` in
the Verilog code is one for the block too, and a clock that the block makes
reaches Verilog later than the clock it is made from, as one assigned with `<=`
does.

**Not in the first version:** `inout` ports (a deposit is not a driver, and
nvc rejects `inout` across its own mixed-language boundary too), several
instances of one wrapper, and VHDL foreign architectures (not in nvc).

**The other way round** — a VHDL or Verilog block inside a siox design's own
testbench — is the same co-simulation with the host on top: the siox
testbench is ported to a host-language top level that instantiates both, or
the siox side is exported to HDL (interoperability item 3). It needs no
mechanism beyond this one.

## Part 3: the simulator interfaces (siox as server)

`sioxc file.siox --emit sim --top Top -o top.sim` builds a simulator of one
entity without a test. `./top.sim --vpi LIB` loads the tool's library before the
run, which lasts until the tool ends it or has nothing left to wait for. The exit
code is 0, 1 when the design failed, or 2 when the run could not start.
`runtime/serve.c` has the objects, their values and the loop, and nothing of VPI,
so both interfaces use it; `runtime/serve_vpi.c` is VPI and `runtime/serve_vhpi.c`
VHPI, with `--vhpi LIB`. Written, `tests/vpi.rs` and `tests/vhpi.rs`.

- **Objects** come from tables of their own (`src/llvm/process/objects.rs`), only in such
  a build. An earlier plan took the waveform tables. These have a `[Logic; N]` as one
  signal per element and no ranges. A name in the tables is the last part only; the
  whole name is put together from the scopes when a tool asks.

  | Siox | VPI | VHPI |
  | --- | --- | --- |
  | instance | `vpiModule` | `vhpiCompInstStmtK`, the top `vhpiRootInstK` |
  | struct, tuple, element of an array of them | `vpiGenScope` | a value of a `vhpiRecordTypeDeclK` |
  | `Logic`, `Bit`, `Bool`, vectors of them, `unsigned`, `signed` | `vpiReg` | `std_logic`, `bit`, `boolean`, vectors of them |
  | `integer`, and a range that does not fit in 32 bits | signed `vpiReg` of 64 bits | `integer`; `vhpiLongIntVal` has all 64 bits |
  | another range | `vpiIntegerVar` | `integer` with that range |
  | enum | `vpiEnumVar`; `vpiStringVal` is the variant's name | `vhpiEnumTypeDeclK`; the value is the position |
  | `real` | `vpiRealVar` | `real` |
  | array | `vpiRegArray` | `vhpiArrayTypeDeclK` |
  | port | as any other | `vhpiPortDeclK` with its mode; none for one with a view |

- **Values** are those of Part 2. A put out of the range of its type is refused with an
  error; the signal keeps its value, and the run ends as failed. cocotb does not look at the
  error of a write, so a test went on, and passed, with a value that was never written. NVC
  1.23.1 writes such a value (12 into a `range 0 to 9`); an assignment in VHDL stops there.
- **Writes** are deposits (`sx_deposit`). A put without delay can be read back at once, and the
  design sees it in the next delta cycle. A force replaces what processes write when the delta
  cycle publishes it; only this executable has that, by the linker's `--wrap`. A signal that a
  connection computes can be deposited to but not forced; a force of one ends the run too.
  Through VHPI a write is of the next delta cycle, together with what the processes of this
  one assign, and is read as before until then. That is what a process of VHDL does, and NVC.
- **Callbacks**, compared with Icarus Verilog and with NVC:

  | Callback | VPI | VHPI | Where |
  | --- | --- | --- | --- |
  | start / end of simulation | `cbStartOfSimulation`, `cbEndOfSimulation` | `vhpiCbStartOfSimulation`, `vhpiCbEndOfSimulation` | after the initial values, before a process runs; after the run |
  | value change | `cbValueChange` | `vhpiCbValueChange` | after a publish, before the processes it wakes |
  | end of processes | | `vhpiCbEndOfProcesses` | in each delta cycle, before what the processes assigned is published |
  | read/write sync | `cbReadWriteSynch` | `vhpiCbLastKnownDeltaCycle` | once the present time has settled; what it puts runs in the same time, and may ask for another |
  | read-only sync | `cbReadOnlySynch` | `vhpiCbEndOfTimeStep` | after the last of those; puts are refused |
  | next time step | `cbNextSimTime` | `vhpiCbNextTimeStep` | when time has advanced, before the timers |
  | timer | `cbAfterDelay` | `vhpiCbAfterDelay` | a list of the server, not events of the design |

  An earlier plan called `cbReadWriteSynch` before the commit of each delta cycle. Icarus
  does not, and cocotb relies on reading settled values there.
- **cocotb** 2.1 loads as it is. Its libraries for the simulators all export
  `vlog_startup_routines` and need nothing of the simulator but the VPI calls;
  they differ in what they work around. The one for Icarus works around nothing that
  matters here. The list of runners in `cocotb_tools.runner` is fixed, so
  `scripts/cocotb_siox.py` has one for Siox, until cocotb takes it. Its libraries for VHPI
  need sixteen functions of the standard and nothing of a simulator. All that the one for NVC
  expects of NVC is that names have no case: it asks for `:TOP:D`. A name in another case is
  therefore found where only one matches. Of `d` and `D` in one entity it reaches only `D`,
  and a write to `d` goes nowhere; so the runner takes the library for Active-HDL, which keeps
  the case. Both are tested.

**Differences from Icarus**, for the same design:

- An input that nobody has written is `x` (`U`), not `z`.
- After a release a register has what the design last assigned to it, as in VHDL. A `reg`
  of Verilog keeps the forced value until its next assignment.
- A register changes one delta cycle after its clock, and what is connected to it
  with it. In Icarus the connected value follows later in the same time.
- An array `[T; N]` goes from 0 up, `memory [N-1:0]` of Verilog down.
- Instances of a generate loop are `name_0`, `name_1`, as in the rest of Siox.

- Of several callbacks on one signal the oldest is called first, in Icarus the newest.

**Differences from NVC 1.23.1**, for the same design in VHDL. `tests/vhpi/probe.c` prints the
same on both, with the number of each delta cycle. These are left out of it:

- A deposit of the value a signal has already is an event in NVC: `'1'` on a clock that is
  `'1'` calls for a change, and clocks the registers. In VHDL an event is a change of value.
- NVC writes a value out of range, such as 12 into a `range 0 to 9`. An assignment in VHDL
  stops there, and here the run ends as failed.
- NVC runs one more delta cycle where a process assigned the value a signal already had.
  Siox does not. What a tool reads is the same; only the number of delta cycles is not.
- A concurrent `y <= x` took no delta cycle in NVC in one case, where VHDL has one, as Siox.
- A `bit` written with the numbers of `std_ulogic`, 2 and 3 for `'0'` and `'1'`, is `'0'` and
  `'1'` here. NVC keeps the 2 and the 3 in a `bit_vector`.
- A callback that was removed still makes NVC stop at its time.
- `vhpiNameP` has the case of the source, as NVC with `--preserve-case`. Two names can differ
  in that only, so capitals would not tell them apart.
- `integer` has 64 bits. Read as `vhpiIntVal`, a value that does not fit in 32 is an error.

**Not yet:** ports of the top with a view, generic entities, a tool's own `$` tasks
(`vpi_register_systf`), and strengths. In VHPI: `vhpi_schedule_transaction`, generics and
constants, whole arrays of numbers or enums as one value, the names of struct and array types,
and the callbacks at the start of a delta cycle or of its processes.

## Headers

Plugins and hosts use the standard headers, so every constant (object types,
properties, value formats, callback reasons) must have the standard's value.
`runtime/vhpi.h` and `runtime/vpi.h` declare the part the bridges call, written
for this project with the standards' names and numbers.

## Delivery order

1. **Facts.** Header licence settled; Icarus's VPI checked for the callbacks
   and puts the bridge uses; cocotb's call lists recorded; two minimal C test
   plugins written (one VPI, one VHPI) for later steps.
2. **Steppable runtime** (written). `sx_sim_*` with the test runner on top. Gate: full
   CI with identical results and waveforms.
3. **Ports and deposit** (written). The table of the block's ports, `sx_deposit`
   and `runtime/outside.c`; unit-tested from C.
4. **VHDL co-simulation on nvc** (written, `tests/cosim.rs`; without enum
   ports). VHDL wrapper, VHPI bridge, `--emit cosim`.
   Milestone: a siox counter inside a VHDL testbench on nvc, its results
   equal to the same siox design's own test.
5. **Verilog co-simulation on Icarus** (written, `tests/cosim.rs`). Verilog wrapper, VPI bridge.
   Milestone: the same design inside a Verilog testbench.
6. **VPI server and cocotb** (written, `tests/vpi.rs`). Plugin loading, design-only build, the VPI
   object model and callbacks. Milestone: a corpus design driven by a cocotb
   test.
7. **VHPI server** (written, `tests/vhpi.rs`). The same core with exact `Logic`; cocotb's
   VHPI path.
8. **Later:** several instances (per-run frames), `inout`, foreign
   architectures on hosts that have them, Verilator, commercial hosts.

Steps 2–4 are the first usable result: siox and VHDL in one simulation.

## Acceptance gates

- Steps 2–3 change nothing for existing executables: full CI identical,
  waveforms byte for byte, no measurable cost when nothing is attached.
- Co-simulation: each corpus design used in a co-simulation test gives the
  same port values, cycle for cycle, as its own siox test; run in default and
  `bitpack` builds; CI installs nvc and Icarus.
- Server: the C test plugins check hierarchy, names, values (every `Logic`
  symbol through VHPI, X/Z through VPI), each callback reason, deposit, force
  and release; compared with nvc and Icarus on an equivalent HDL design where
  one exists.
- cocotb: at least one corpus design under a cocotb test in CI.

## Open questions

1. **cocotb in CI.** The tests skip where cocotb is not installed. Should CI
   install it, and does the runner go to cocotb itself?
2. **Several instances.** Wait for per-run design frames, or load one copy of
   the library per instance (`dlmopen`) in the meantime?
3. **Wrapper types.** Enums as generated VHDL enumerations or as plain
   vectors; `integer` as VHDL `integer` (32-bit in most tools) or always
   64-bit `signed`.
4. **VHPI name case** (server): settled, both `vhpiNameP` and `vhpiCaseNameP` have the case
   of the source.
