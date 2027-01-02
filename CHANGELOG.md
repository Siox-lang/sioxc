# Changelog

All notable changes to `siox` are recorded here. The project is pre-release
(**Phase 1: simulation-first**), so everything lives under *Unreleased*; the
format loosely follows [Keep a Changelog](https://keepachangelog.com).

The core pipeline — lexer, parser, name resolution, type/kind checking,
elaboration, digital IR, and a delta-cycle simulator with `#[test]` discovery,
assertions, and VCD export — predates this changelog. See
[`siox-paper/docs/architecture.md`](https://github.com/Siox-lang/siox-paper/blob/main/docs/architecture.md) for the compiler pipeline.

## [Unreleased]

### Added
- **Tests built with `-g` run nearly as fast as others.** At each statement a debugger was given
  a copy of every value it cannot read in place; now only of those that changed. 1,000 instances
  with a register take 5 ms in place of 2 s, and 4,000 take 15 ms in place of 34 s. What GDB
  shows at each stop is the same.
- **cocotb, and other VPI tools, drive a Siox design.** `sioxc counter.siox --emit sim --top
  Counter -o counter.sim` builds a simulator of one entity, without a test. `./counter.sim --vpi
  LIB` loads the tool's library; `-o FILE` writes waveforms, and `+NAME` is an argument for the
  tool. For cocotb 2 `scripts/cocotb_siox.py` has the runner `Siox`, used as the others of
  `cocotb_tools.runner`. A tool finds signals by name in the instances, structs and arrays, reads
  and writes them, forces and releases them, and is called at changes, times and the phases of a
  time step, in the order in which Icarus Verilog does it. A write of a value that the type
  does not have, and a force of what a connection computes, ends the run as failed, as an
  assignment out of range does; cocotb by itself would go on. `Logic` is `0`, `1`, `x` or `z` there.
  Not yet: ports with a view.
- **VHPI tools drive a Siox design too**: `./counter.sim --vhpi LIB`, and in cocotb
  `runner.test(..., hdl_toplevel_lang="vhdl")`. The tool sees the design as one of VHDL: all
  nine values of `Logic`, structs as records, enums with their names, and the delta cycles and
  callbacks of NVC, in which a write is what a process would assign. Names keep their case.
- **Tests of thousands of instances build in seconds**: 4,000 instances with ports in a
  test's array take 1.7 s and 170 MB in place of 14.9 s and 1.8 GB, and the time goes with
  the number of instances, no longer with its square. The same holds for instances in an
  entity (16,000: 9 s in place of 49), for an instance array read by index, and for arrays
  of elements wider than 64 bits, which could take minutes.
- **Arrays of `Bit`, `Logic`, `Bool` or an enum between instances build and run in time.**
  4,000 inputs in a test's array build in 1.9 to 2.4 s in place of 17 to 36, and 4,000 connected
  inside an entity in 2.3 to 3.2 s, of any type, in place of 23 to 38. 250 of `unsigned<1>` take
  0.7 s in place of 7. A connection runs when its array changes, no longer in every step of a
  test: a test that writes one `Bit` of an array in each clock cycle runs 3 times as fast with 34
  elements, 5 times with 200 and 18 times with 1,000. `scripts/bench/many_ports.py` measures it.
- **A Siox block inside a VHDL or Verilog simulation.** `sioxc block.siox --emit cosim --top
  Block -o block.so` writes a library, and beside it the entity `block.vhd` and the module
  `block.v` with the same ports. A testbench instantiates one of these; NVC loads the library
  with `--load=./block.so`, Icarus Verilog with `vvp -m./block.so`. In VHDL the block's signals
  change in the delta cycles where those of the same block in VHDL would. In Verilog the block
  is as one that assigns with `<=`: it reads its inputs at the clock's edge, before any `<=`
  changes them. Verilog has `x` for `U`, `X`, `W` and `-`, and `0` and `1` for `L` and `H`.
  Ports can be `Logic`, `Bit`, `Bool`, vectors of them, `unsigned`, `signed`, `integer`, `real`,
  enums and structs of these; not yet arrays of vectors or enums, or `inout`.
  A host can have many instances of a block, each with its own state; a message says which one.
  An enum is a type of the package `Block_types` in `block.vhd`. In Verilog it is the number the
  source gives the value, with a constant for each: `dut.State_Run`.
- **A generic entity can be the top of `--emit cosim` and `--emit sim`**, with its arguments:
  `--top "Fifo<8, DEPTH = 16>"`. For another simulator that block is `Fifo_8_16`, so one
  simulation can have several sizes. In cocotb they are `parameters={"WIDTH": 8, ..}` of `build`.
- **Assignments run together across delta cycles where no process can tell.** They store
  their values directly, publish nothing and wake nobody. 200 registers with 8 assignments
  behind each take 20 ms for 5,000 clock cycles in place of 79, and 1,000 registers with one
  behind each 45 in place of 68. What a test sees is the same, and so are the waveforms. A
  debugger still steps through each assignment. What the compiler cannot decide runs as before.
- **`--emit groups`** lists those groups, and for each other assignment the process that
  would see it, or what else keeps it apart.
- **Each test starts its random numbers anew**: `rand()`, `randint` and `uniform` give a
  test the same numbers alone, with a filter, and after other tests. `seed` counts for the
  test that calls it.
- `print!` and `warn!` write a text with a NUL in it whole; `print!("a\0b")` gave `a`.
- **Registers of a clock run as one process of the scheduler.** Processes that wake on the
  same signals, and can neither fail nor call C, are woken and called once, up to 64 at a
  time. 1,000 counters over 2,000 clock cycles take 6.4 ms in place of 13.0, a pipeline of
  1,000 stages over 20,000 takes 284 in place of 370. No delta cycle moves. In a debugger
  each keeps its lines, and `next` out of one goes to the next.
- **Waveforms are written several times faster**: values are turned into text 64 bits at a
  time, not bit by bit. A pipeline of 1,000 stages over 2,000 clock cycles takes 135 ms with
  a VCD in place of 1,444, and 239 with an FST in place of 1,244. The contents are the same.
- **A write of an element of a test's array reaches only the inputs connected to it.** It gave
  every input of the array its value again: filling 16,000 of them took 1,324 ms and takes 12.
- **Fixed: a write by an index could change another element.** With `let d: [unsigned<8>; 12]`
  on the inputs of instances, `d[i] = 1` made an unset `d[3]` 255: LLVM read its codes from the
  word that was written. Some values of 129 to 1,024 bits were concerned.
- **An array whose elements are ports of many instances is committed once a cycle**, not
  once for each connection: 1,000 counters in one array take 56 ms in place of 1,491.
- **Large designs simulate 15 to 22% faster**: a change wakes the processes that wait for
  it 64 at a time (1,000 and 10,000 registers on one clock).
- **Writing a waveform costs what changes, not the size of the design**: a sample no longer
  compares every signal. 1,000 idle counters over 1,000 clock cycles take 28 ms with a VCD,
  as without one; it was 84 ms. The files are the same.
- **A literal takes the type of the place it stands in**, as in VHDL: `v or "00001111"`,
  `"00001111" or v` and `v and x"0F"` on a plain array, `u + "0001"` and `u > "0001"` on
  numbers of any length, and `match v { x"81" => .. }` on a `[Logic; N]` or `[Bit; N]`.
  `unsigned("0101")` has the length it spells: `integer(unsigned("0101"))` gave
  210453397552. Bitwise operands of two lengths, and text with a character that is no
  value of the element, are errors.
- **`[Logic; 8](u)` and `[Logic](u)` convert a value into an array**, as VHDL's
  `std_logic_vector(u)`. The length is checked, or taken from `u`. Any `impl From<S> for
  [T]` gives it; std has them from `unsigned`, `signed`, `ufixed`, `sfixed` and `float`, and
  between `[Bit]` and `[Logic]` (`to_bitvector` and `to_stdlogicvector`). An alias of an
  array type converts by its name.
- **A concatenation has the type of its parts**: `{ l, v }` with a `[Logic; 2]` is a
  `[Logic; 3]`, and is stored in an `unsigned<3>` as `{ l, unsigned(v) }`.
- **Fixed: `ufixed<8, 4>(v)`, `sfixed` and `float` of a `[Logic; 8]` keep every element**;
  a `'Z'` became `'0'`, and more than 64 bits were lost.
- **`x"8F"` fills a plain array of bits**: a `[Bit; 8]`, a part of a joined value beside
  text (`{ v, "0Z01" }`), and a comparison, where `v == x"80"` on a `[Logic; 8]` was false.
- **Fixed: an ascending vector was reversed when stored in a `[Logic; N]`**; the leftmost
  element comes first. An `Assign` whose body loops was skipped and the bits were copied.
- `unsigned(v)` has the length of `v`, so it prints and compares without a variable.
- **`[value; count]` repeats a value** in an array, as its type is written:
  `[7; 4]`, `[0xAB; 2..5]` with the labels 2 to 5, `[[0; 4]; 2]`. It is VHDL's
  `(others => value)`. The count is a constant; the value is evaluated once. A
  single bit also fills a vector: `let v: unsigned<8> = ['1'; 8];`.
- A concatenation into an array joins whole elements and arrays of them:
  `let c: [T; 3] = { a, x };`.
- **Fixed: an unset `Logic` arrived as `'1'` on a `Bit` port** of an instance inside a
  design. A connection between `Logic` and `Bit` gives what `Bit(l)` does, for one bit,
  an element (`v[1]`, which was a width error or `'1'`), a slice, an array and an
  output. A test can write a `[Logic; N]` that is on a `[Bit; N]` port.
- **Fixed: a number pattern of a `match` took an unknown bit for 0.** `match u { 0 => .. }`
  took the `0` arm for an unset vector, and `8` took `"1X0Z"`. Only `_` takes a vector
  with an unknown element, as `when others` in VHDL and as `u == 0` already was.
- **An unknown bit shows when a vector is printed.** `{}` printed `"1X0Z"` as `8` and an
  unset vector as `0`. It prints the elements (`1X0Z`, `UUUU`) when one is unknown, and
  the number otherwise; `{:b}` prints the elements as VHDL's `to_string`, `{:x}` and `{:o}`
  the digits of `to_hstring` and `to_ostring`: `Z` where all bits are, `X` where another
  is unknown.
- **Fixed: `{ x, y } = c` took a vector that counts up from the wrong end.** With
  `c: [Logic; 2] = "10"`, `x` was `'0'` in a design. The parts take the elements from
  the leftmost on, as VHDL's `(x, y) <= c`. A split also works into variables, in a
  test, and from a joined value: `{ a, b } = { b, a }` swaps.
- **The VHDL mirror suite.** `tests/mirror/NAME.siox` holds small tests and
  `tests/mirror/NAME.vhd` the same tests as VHDL testbenches; `tests/vhdl_mirror.rs`
  compares what each test reports, and whether it passes, with what NVC 1.23.1
  reported for its twin (`NAME.txt`, written by NVC with `SIOX_MIRROR_BLESS=1`).
  98 files with 629 tests agree: waits and time, signals and events, clocked
  logic, numbers, the nine-valued logic and resolution, hierarchy, types and
  statements. 18 pairs that do not agree yet wait in
  `tests/mirror/open/`, 23 for differences that are decided are in
  `tests/mirror/decided/`, and 9 programs that both sides refuse in
  `tests/mirror/refused/`. These are run too: a record has what both sides
  report, so a difference that changes or goes away fails the suite.
  House rule 10 names the suite and lists what is decided.
- **Whole designs are compared with VHDL by waveform.** `vhdl/` in siox-tests has
  VHDL twins of 15 corpus designs (a FIFO, a register file, a UART, SPI, a RISC-V
  ALU and decoder, two clock domains, shared buses, registered structs and more),
  and `scripts/compare-vhdl.py` compares every signal of the design, internal ones
  too, at every time with what NVC gave. `scripts/test-corpus.sh` runs it. All
  agree.
- **`#[derive]` writes operators** for a newtype: `Add`, `Sub`, `Mul`, `Div`,
  `Rem`, `Neg`, `Not`, `And`, `Or`, `Xor`, `Shl`, `Shr`, beside `Eq` and `Ord`;
  generic newtypes and newtypes of newtypes included. A failure in one is
  reported at the line that uses the operator.
- **Unused variables are reported** (`unused_variable`, W-P023), as rustc does: a
  `let` of a function or process, a parameter, a name a pattern binds or a loop
  variable that nothing reads, with the edit that silences it (`_x`, or
  `field: _`). A variable that is only assigned is reported once, in place of its
  dead assignments.
- **`#[track_caller]`**, as in Rust: a failure in the function is reported at the
  line that calls it, however the call is run and also from a compiled library.
  A tracked function called by a tracked one reports that one's caller. std has
  it on `unwrap`, `expect` and their `_err` forms, `from_str_radix`, `/` and `%`
  of the vectors, `/` of fixed point, `math::rem` and `mod`, the arithmetic and
  literals of `time`, `Vec`'s `insert`, `remove`, `swap_remove` and `swap`, an
  array's `swap`, and an index into a `linalg` type.
- **Compiled libraries.** `sioxc lib.siox --emit metadata -o lib.smeta` writes a
  checked library, and `--extern lib=lib.smeta` builds with it: its source is not
  read, and may be gone. `-L dependency=DIR` says where the libraries of a library
  are; `--crate-name` and `-C metadata=TEXT` name one. The crate name is also that of
  the library's root module, so two versions of a library can be in one program.
  `--emit object,metadata` writes the library beside the object in one run. A program
  with a module of its own that has the name of a library uses its own.
- **Fixed: a literal chosen by `if` or `match` beside an operator.** In
  `a == if c { '1' } else { '0' }` with `a: Logic` the literals were characters, and the
  comparison was always false; `and` and other operators refused them, and `unsigned`
  beside `if c { "10" } else { "00" }` counted wrong. They take the other operand's type,
  as a literal alone does, also in tuples, arrays and generic arguments.
- **An input that several instances read is one signal.** The ports connected to an
  input of the entity under test kept a copy each, which ran for every change of that
  input. They are the input itself now, as other connected ports already were: 100
  adders on one input simulate twice as fast (30 to 14 ns each per step). The same
  holds for the ports a testbench variable drives: a clock for 100 instances is staged
  and committed once, not 100 times (10% faster for 100 counters). What else is to
  become one signal is in `docs/proposals/signal-aliases.md`.
- **A test's variable between two instances is the output it shows.** With `.y = w` on
  one instance and `.a = w` on the next, the test's `w` drove the input itself and a
  connection copied the output to it as well. Where no process writes `w`, the input is
  now the output and `w` only observes: a chain of 16 adders linked this way simulates
  45% faster (512 to 280 ns per step), as fast as inside an entity. A test that writes
  `w` behaves as before.
- **An array handed whole to a port is connected wire by wire.** `.a = w` of an
  instance, where `w` and the port are arrays that the design only names by a constant
  index, kept both as one signal each: every process of the instance woke for a change
  of any element. Both are now a signal for each element, and each element of the port
  is the element it is connected to, through any number of levels. 16 stages over
  arrays of 16 elements simulate 7.7 times faster (3.3 to 0.43 us per step). Where the
  array reaches a memory, read by an index at run time, it stays one signal. `w[-2]` of
  an array that counts from below zero is a constant index as any other.
- **An array of wires is a signal for each wire.** `let w: [unsigned<8>; 65]` between
  generated instances was one signal, as a memory is: a change of one element woke every
  reader of any element, and each writer put the whole array back. In a test, an array
  of vectors or structs that the design only names by a constant index (`w[3]`, `w[i]`
  of a generate loop, `w[i].valid`, the stages of a shift register) is now a signal for
  each element, or each field of one, and a port on an element is that element. A chain of 64 stages simulates 30 times faster (33
  to 1.1 us per step). An array indexed at run time stays one signal. A waveform shows
  the same names and values; a debugger lists the elements of such an array one by one.
- **A clocked process wakes for its clock alone.** What a process reads only under an
  event (`d` and `q` of `if clk.rising() { q = q + d; }`) is sampled at that event and no
  longer wakes it, as VHDL's `process (clk)`; a reset tested outside the edge still does.
  A counter ran three times for each clock cycle and now runs twice. With the scheduler's
  failure check reduced to one test, a design of 1000 counters simulates 26% faster.
- **Fixed: a declared value was an event at time zero.** A testbench's
  `let clk: Bit = '1';` gave the hardware a rising edge before the test began, and a
  register took its input then. The value a signal is declared with is the one it starts
  with, as in VHDL; what hardware computes from it at time zero is still an event.
- **Simulation of large designs is much faster.** A delta cycle costs what changes in it.
  It copied and tested every signal of the design, so a step of a clocked counter took
  67 ns alone and 3.5 µs beside 8000 signals that never change; it now takes 70 to 80 ns
  in both. The same holds for registers on another clock and for processes that wait.
- **Faster writes to arrays of small elements.** `a[i] = '1'` in an array of `Logic`,
  `Bool` or an enum stores the word the element is in, where it copied the whole
  array: a loop that fills 256 of them takes 7 ms where it took 26.
- **`core` and `std` are checked once.** The first build stores them as checked in
  the user's cache directory (`~/.cache/siox`; `SIOX_CACHE_DIR` sets another, empty is
  off), and later builds read them: a one-line test builds about 20% faster, and
  checking it takes about half as long. The truth tables of `Logic` are kept beside
  them: 20% off a check and 9% off a one-line test build. Embedders ask for it with
  `Compiler::with_std_cache`, and `compiler::cache_directory` is where `sioxc` has it.
  A compiler built without LLVM reads what one with it wrote.
- **`for e in v` in hardware**, over any array of fixed length: in a process, and
  as a generate over a constant array, one copy per element.
- **Parallel code generation** for native test executables, as rustc's
  `-C codegen-units`: after the design module is optimized whole, its
  functions are divided into partitions that LLVM compiles to objects on
  separate threads. `--codegen-units N` sets the count (default: the host's
  threads, at most 4; `1` is serial); small modules, `-g` builds and single
  objects stay one unit. Output is unchanged. Designs of 50 to 400 distinct
  entities compile 17 to 26% faster; the corpus's programs are too small to
  divide and take the same time.
- **Test environment.** `std::sim::now()` is the time of the current cycle;
  `std::fs::write` and `append` write files; `std::env::arg("seed")` reads
  `--arg seed=5` of the test executable; `eprint!` writes to standard error.
  `#[should_fail]` has a test pass exactly when it fails, and `#[ignore]` leaves
  one out until `--ignored` or `--include-ignored` asks for it.
- **`assert_eq!`, `assert_ne!`, `matches!`, `unreachable!`, `todo!`**, and
  `write!` on a `String`. `assert_eq!` prints both values when it fails.
- **More of Rust's library.** `TryFrom`/`TryInto`, `String::parse`,
  `from_str_radix`, `checked_*` and `overflowing_*`, the rest of the methods of
  `Option`, `Result`, `Char` and `String` that take no closure, methods of fixed
  arrays (`contains`, `sum`, `sort`, ...) that mostly work in hardware too, more
  `real` functions, and `mem::take`.
- **Parallel optimization and code generation** for native test executables, as
  rustc's `-C codegen-units`: the design is divided into units that LLVM
  optimizes and compiles on separate threads. `--codegen-units N` sets the
  count (default: the host's threads, at most 4; `1` is serial); small modules,
  `-g` builds and single objects stay one unit. Output is unchanged. Designs of
  50 to 400 distinct entities compile in about half the time of one thread; the
  corpus's programs are too small to divide and take the same time.
- **Signals known at compile time are read in place**, which takes about 15%
  off the instructions a long simulation runs.
- **Connected ports share their signal.** A port connected to a whole signal
  of its type is that signal, as in VHDL, instead of a copy one delta cycle
  later, so a clock reaches every level of the hierarchy in the same delta.
  A waveform gives all names of one signal one identifier, and now shows the
  value of `inout` ports.
- **Delta cycle limit.** A test whose design still changes after 10000 delta
  cycles at one simulation time fails and names the changing signals; it used
  to hang. The test executable's `--stop-delta=N` changes the limit, and 0
  removes it.
- **Testbench recursion** (#85, #89, #90, #92–#94). A function whose body is
  one value calls a shared native copy, and one with loops that keeps to its
  own locals calls its body natively; any other recursive function keeps a
  frame per call on a per-process runtime stack, so effects and `await` work
  inside it. A type that holds itself through a `Vec` compares with its
  derived `Eq`. Written parameters are copied back to local arguments on
  return; writing a signal or storage argument is `E-P038`. Runaway recursion
  fails the test with a message instead of overflowing the stack.
- **Runtime-sized arrays in testbenches** (#87, #91, #95–#98, #100):
  `read<T[]>(path)` sizes an array to the file, for any packed element width
  and fixed-array elements; `xs[i] = v`, `xs.push(v)`, `'length`, iteration
  and `T[]` parameters. Arrays are values (assignment copies). `Logic[]`/`Bit[]`
  read a text file of symbols, VHDL textio style. `integer[][]` and
  `string[]` nest. Computed file paths for `read`/`exists` (#84).
- **Tuples** (#74): `(a, b)` values, types, destructuring, matches and
  returns, lowered through generic structs.
- **Native source debugging** (#72): `sioxc --test -g` emits Siox source DWARF
  for GDB, with optimization disabled.
- **`print!` formatting** (#40, #43): Rust format specs, struct/array/vector
  forms, `{:?}`, and `core::fmt::Display` with `write!`.
- **Numbers in std** (#33, #56, #59–#65): fixed-point division and resize,
  float division and square root, fixed ↔ float conversions,
  `std::math::sqrt` for every number type, real math as compiler intrinsics,
  and the promotion ladder `integer → unsigned/signed → fixed → float → real`
  through `From` constructors; a binary point is part of a fixed/float type.
- **std surface** (#41, #44, #45): Rust's integer methods on `unsigned`/
  `signed`, `math::cmp`/`clamp`, `std::mem::swap`/`replace`, `%` as the core
  `Rem` operator, `Logic[]` results and vector equality.
- **Matching** (#47, #52): `std_match` bit patterns, expression and range
  patterns, union coverage analysis with shared endpoints.
- **Language conveniences** (#38, #53–#55): `#[inline]` and shared value
  functions in simulation, `T<args>::f(x)` associated calls, type attributes
  (`pub attr name: T = …;` in an implementation), group declarations
  (`let a, b: T = v;`).
- **Hardware bodies** (#42, #57, #67–#69): typed lets and element writes in
  hardware functions, loops in functions called from operators, loops with a
  non-constant bound simulate (`W-P019`), value parameters of a generic struct
  size its fields, arrays of view ports.
- **Benchmark harness** (#77): `scripts/bench.py` measures compile time,
  memory, binary size and run time per build mode and compares two runs.
- **Packed logic semantics are now owned by std source.**
  `std::logic::LogicEncoding`, modeled on VHDL `std_logic_1164` conversions,
  supplies each variant's value bit, binary/metavalue class, high-impedance
  class, and X01 normalization. Elaboration also folds the ordinary scalar
  `Operator` bodies into per-element `Design` truth tables. IR, native packed
  indexing, arithmetic poisoning, and VCD/FST rendering no longer use
  discriminant intervals, `disc & 1`, symbol matches, or duplicate logic
  tables. `ULogic` now follows IEEE declaration order while explicit values
  retain its stable packed ABI; the exhaustive `nvc`-derived logical and
  resolution regressions pass unchanged after the reorder.
- **Entities may own public associated functions.** A `pub fn` without `self`
  in an entity `impl` is callable as `Entity::function(...)` across modules and
  lowers in both hardware and native testbench expressions. It has no instance
  scope and cannot capture ports or implementation state. Public receiver
  methods and calls through instances remain rejected until their generated
  port and scheduling semantics are implemented.
- **An overwritten assignment is no longer range-checked.** A driver that a
  later unconditional one replaces never reaches the signal, but the check ran
  per driver, so `t = a + 5; t = 2;` failed a test with "`t` left its range
  0..10 (it was 13)" while `t` held 2 — the compiler's own `W-P014` had just
  called that line dead. Both the combinational and clocked paths now skip
  writes a later unconditional write to the same target subsumes.
- **A comparison with an unknown operand is false.** `"0000X000" < "00001100"`
  answered *true*, comparing 8 against 12 on the value plane, so a testbench
  checking a poisoned result against an expected number passed. `numeric_std`
  answers false, and true for `/=`. A guard existed but reached only `<` and
  `>`; `<=`, `>=`, `==` and `/=` arrive through `<=>` and an `Ordering`, leaving
  nothing to match on. Comparisons are now marked where they are built and
  resolved once metavalue companions exist, which is also what makes a
  *computed* operand work.
- **Vector metavalue semantics follow `std_logic_1164`.** A generated
  differential against `nvc` — 13 operations over 11 operand patterns, read per
  element — disagreed on 80 of 143 results, from three causes, now all fixed:
  `xor`/`nand`/`nor`/`xnor`/`not` poisoned the whole vector instead of applying
  the table per element (std spells them arithmetically, so the companion saw a
  subtraction); shifts dropped the metavalue plane entirely; and `'L'`/`'H'`
  counted as unknowns rather than as the weak 0 and 1 they are, so a pull-up's
  `'H'` poisoned every operation applied to it; and every unknown was reported
  as `'X'` where the tables let `'U'` dominate, losing the distinction between
  "never driven" and "driven to conflict". siox now matches `nvc` on all 312
  comparisons of the widened sweep.
- **A metavalue survives being copied, and a testbench can see it.** Two
  defects found by differential-testing against `nvc`. Metavalue propagation
  collected its work from the companions that existed *before* it ran, so a
  metavalue travelled exactly one hop from its literal: `t = mv; u = t;` left
  `u` reading back as `'1'` rather than `'X'`. And a testbench element read
  compiled to a value-plane bit compared against a discriminant, so
  `y[7..7] == 'X'` could never be true while `== '0'` was true whenever the bit
  was 0 — a testbench could confirm a value the design does not hold.
- **A nested aggregate can be read as one value.** `cp = seed.inner` and
  `a = w[0]`, where the field or element is itself a struct, were rejected with
  "has no hardware form". Only a bare name reached the aggregate read, so a
  nested one was lowered as a scalar — which an aggregate has none of. Writing
  already worked, so a struct array could be filled but never read back.
- **A generate block may declare a sub-instance fed a struct-array element.**
  `for i in .. { let s: Bump = { .i = w[i] } }` was rejected with "`w[0]` has no
  hardware form" while the same instances written out by hand compiled — a
  generate loop is defined by its unrolling, so the two disagreeing was the
  defect. The behavioural walk skipped the assignment spelling of a generated
  instance but not the `let` spelling, and lowered the declaration a second time
  as if it were data.
- **A connected struct local keeps its initializer.** `let p: Packet = Packet
  { .id = 1 }` powered on at zero as soon as `p` was wired to an instance port:
  the routine that declares struct locals hands a *connected* one to the general
  `let` path, and that path skipped any typed construction as "an instance", so
  both halves believed the other had written it. Nothing failed — the testbench
  and the design read the same zero — so a testbench written this way silently
  drove the wrong stimulus.
- **Implemented proposals are no longer proposals.** `docs/proposals/` now
  holds only outstanding designs; the records for storage layout, X/Z vector
  propagation, timing/`await` and source-level debugging moved into
  `architecture.md`, `simulation.md`, `interoperability.md` and `testing.md`.
- **Diagnostics show the offending line with a caret.** Both compile
  diagnostics and runtime failures now render the source line and a caret under
  the column, through one shared `SourceMap::snippet` so the two cannot drift.
  A runtime snippet is embedded at compile time, so a generated executable
  never reads the source and stays correct if the tree moves on.
- **A runtime failure names its source.** A failing `assert!`, a range
  violation, and a failing `read<T>` now print `--> file:line:col` beside the
  message: the assertion points at its own statement, the range violation at
  the assignment that left the domain, the read at the `let` that asked for the
  file. No debugger is needed, which is what a CI log wants.
- **Hardware signals are readable by siox name in a debugger.** A signal is not
  a variable — it lives behind an accessor — so DWARF alone cannot describe
  one. A `-g` build therefore carries every signal's hierarchical path *and*
  the lookup over it, as three ordinary functions in the binary:
  `call sx_dbg_print("c.n")`, `call sx_dbg_list("f.mem")`, and
  `print sx_dbg_get("c.n")` for a value an expression can use. Nothing has to
  be sourced. A value wider than a machine word prints whole, in hex. (An earlier cut of this shipped a `scripts/siox-gdb.py` for gdb;
  embedding the equivalent script in the binary would have needed the user's
  `auto-load safe-path` widened, so plain functions won instead.)

### Changed
- **A process of a test without `await` follows what it reads**, as one of an entity does and as
  VHDL's `process (all)`. `process { c = b + 1; }` ran once, at time zero; now `c` follows `b`, and a
  process that only checks or prints `b` runs again when `b` changes. `process { clk = not clk after
  5ns; }` is a clock, where it toggled once. A process that waits still runs its statements once.
- **An item of a module is declared above its first use**, as in VHDL: a `const`, `fn`, `extern "C"`
  function, `struct`, `enum`, `type`, `view`, `trait`, `entity`, `attr` or `macro`, and a `use` above
  what it imports. So are the `const`s and `fn`s of a plain `impl`. Else the name is an unknown one
  (E-P001), with the line of the declaration and a fix that moves it together with what it needs.
  That holds also where a library has an item of the name: with your own `max` further down, `max(a, b)`
  took yours, and is an error now. An item may use itself. Functions that call each other need a **forward
  declaration**: `fn odd(n: integer) -> integer;` above, and the body below in the same module or
  `impl`, with the same signature. The `impl` of an entity may stay below its instances, the functions
  of a trait and of an `impl Trait for T` have no order, and a module is visible as a whole in the
  modules that import it, also where two import each other.
- `--emit expanded` prints the items of a module in order, and a forward declaration where functions
  call each other: what expansion makes, such as the struct of an enum with data, was at the end,
  below its uses.
- **A function without a body in an `impl` is an error** (E-P003) if it is no forward declaration. It was
  accepted, and only a call of it failed.
- **A signal or an instance is declared above its first use**, in an entity and in a test, as in
  VHDL. `y = s; let s: integer = 2;` is an error (E-P001) that names the line of the `let`, with a
  fix that moves it where that is enough. It ran before, but `let a: integer = b + 1; let b: integer = 4;`
  in a test gave 1. The `let` is in scope to the end of its entity, scoped block or generate,
  in connections, initial values, types and processes; where a process stands counts, and no `let` is
  in scope in its own initial value. Two instances that feed each other are declared first and
  connected after: `let e1: A; let e2: A; e1.a = e2.y; e2.a = e1.n;`.
- **An attribute is bound below the `let` it is on**, as in VHDL: `attr keep for s = true;` above
  `let s: ...` is an error (E-P001), with a fix that moves the `let`. The fix for the old
  `#[keep] let s: ...` writes it below.
- A variable of a process that is used above its `let` is reported with the line of the `let` and
  the same fix. An unknown name in the type of a variable, `let c: [integer; n::length];`, is
  reported as that, where "no native code for something here" was.
- **Each process and each connection of a test that assigns an input port is a driver of it**,
  as in an entity and in VHDL. `let e: Sub = { .a = x }; process { e.a = 7; }` is an error
  (E-P014, at the write of the process); the last value written was used without a message. So are
  a connection after the declaration beside a process, two processes, and two connections
  (`let e: Sub = { .a = x }; e.a = z;`). Write the port in one place: connect a signal and assign
  that in the process. Assignments of different elements or fields are no conflict.
- **Two drivers of a `Logic` input resolve in a test too**: different values give `'X'`, and
  `'Z'` yields. So it is for arrays of `Logic`, `unsigned`, `signed` and every type with a
  `Resolve`. Two connections were an error there. A process drives its type's default until it
  assigns the port, which is `'U'` for `Logic`, as in VHDL.
- **An `inout` port connected after its instance is declared is an error everywhere** (E-P003):
  `e.p = n;` in a test, and for an element of an array in an entity, drove the port alone, and
  what the instance drove never reached `n`. Connect it where the instance is built.
- **An open side of a slice is the declared left or right**, not the low or high one: `v[..4]`
  of an `unsigned<8>`, which is `7..0`, is bits 7 to 4, and `v[4..]` bits 4 to 0. They were
  the other way round, though `unsigned<7..0>`, the same type, had it so already. `u[..4]` of
  an `unsigned<0..7>` is 0 to 4.
- **A slice keeps the labels of what it is taken from**, as in VHDL: `v[1..3][1]` is `v[1]`,
  and `v[1..3][0]` is an error, or a failure of the test where the index is not constant. It
  counted from 0 for an array. The same holds for a slice of a slice, for one that is written,
  and for one read with bounds known only at run time. A place with a range of its own gives new labels:
  `let s: [integer; 0..2] = v[1..3];` has 0 to 2. A parameter or variable without one
  (`x: [integer]`) keeps those of the slice, so a function over it reads `x[x::low]` for the
  first element, not `x[0]`. A `Vec` and a `String` count from 0 always.
- **A parameter has the labels it declares**: `x: [integer; 0..2]` of a call with `w[5..7]`, or
  with a whole array from 5 to 7, counts from 0 to 2. It had those of its argument.
- **A write through a slice of an array with bounds known only at run time is an error**
  (E-P017): `n[k..k + 2][i] = 9` changed a copy and `n` kept its value. Write `n[i] = 9`.
- **What a test declares is a signal, also where one process alone uses it.** `let n: integer = 0;`
  outside a process, then `n = 5; print!("{}", n);` in one, prints 0, and 5 after `await 0ns;`,
  as a signal of a VHDL testbench does. It printed 5 until a second process used `n`. A count
  or a sum that is read back at once is declared inside the process: `process { let n: integer
  = 0; .. }`. A test that writes and reads its values in statements outside a process waits
  between the two: `await 0ns;`. A declared value still counts at once.
- **A `Vec` or `String` that a test declares is a variable for all its processes.** Two `push`
  calls without a wait between them left one element where a second process used the list.
- **A negative number that divides, or is divided by, an `unsigned` is an error**
  (E-P003 for a constant, a stop at run time), as VHDL refuses it for NATURAL;
  convert the vector first: `integer(x)`.
- **A constant that does not fit the vector beside it is E-P003 also where both
  are constants** (`300 + K` with an `unsigned<8>` K).
- `Num([Bit; 8])`, `Bit([Logic; 8])` and `xor` on a vector type that does not
  declare it are E-P003.
- **Designs and tests with large arrays build in a fraction of the time**: a register
  `[unsigned<8>; 4096]` in 0.2 s in place of 55, `[integer; 512]` in 0.15 s in place of 80,
  and arrays of 65,536 elements in seconds; the same with `-g`, and for an array that many
  instances drive. `--emit ir` prints a fill once.
- **A number beside a vector counts in full in `/`, `%` and comparisons**, as
  numeric_std does: `unsigned<8>` 200 / 300 is 0 (it was 4), and a `signed<16>`
  holding 0xFFF0 equals -16 and `0xFFF0`, not 65520. `+ - *` and the bitwise
  operators still wrap the number into the vector.
- **An `impl` needs its trait or one of its types in the same package** (E-P026):
  `impl Add<integer, integer> for integer` in a program is an error. A new operator
  word on a library type stays legal; two libraries that add the same one cannot be
  used together.
- **`and`, `or`, `xor`, `nand`, `nor`, `xnor` of `unsigned` or `signed` need operands
  of one length** (E-P003), as plain arrays do; `resize` the shorter.
- **A generic function is checked even if nothing calls it.**
- **A constant outside its range is a compile error wherever it is stored**: a field,
  an element, a tuple, an argument, a result or a port.
- **A start value that cannot be computed is an error** (E-P021), never a silent 0.
  std's vector methods and operators fold in constants and start values.
- **Large libraries and designs build faster**: a program using one entity of a
  library of 1,600 builds in 1.0 s instead of 2.9, and one using all of 400 in
  3.4 s instead of 6.9. Names, imports, signals and layouts are looked up
  instead of searched for.
- **A vector is stored in one of another type only with a written conversion or
  an `Assign`**: `ufixed` and `sfixed`, fixed point and an integer vector,
  `float`, and a type declared with `#[vector]`, as `unsigned` and `signed`
  already. Between formats the conversion converts the number; otherwise it
  rereads the bits and costs nothing.
- **A plain array of bits and a vector of numbers convert only where it is written**, as in
  VHDL: `unsigned(v)` and `[Logic](u)`, also for a port, an argument, a returned value and
  each part of a joined one. std's ten `Assign` implementations between `[Logic]` and the
  numeric vectors are gone, and a `[Bit; N]` on a number port is written
  `unsigned([Logic](b))`.
- **`Assign` replaces `Into`** (owner, 2026-12-30): the implicit conversion of a
  stored value is written on the type that takes it, beside the operator
  traits in `core::ops`: `impl Assign<S> for T { static fn assign(value: S) -> T }`
  for `impl Into<T> for S { fn into() -> T }`. `T(x)` is `From`, `a = b` is
  `Assign`. It gives the value and nothing else: when a signal changes and who
  drives it do not depend on it. `x.into()` is gone with it: store `x`. An old
  `impl Into` is an error that shows the new form.
- **A vector of `Logic` starts at `'U'`, as in VHDL.** An `unsigned`, a
  `signed` and a newtype over one that is declared without a value has `'U'` in
  every element, as a signal, a variable, a port, a field or an element of an
  array; it started at 0. A register or counter without a start value or a
  reset stays unknown: arithmetic on it gives `'X'`, and `==` with it is not
  true. Give it a value where it is declared (`let n: unsigned<8> = 0;`) or
  reset it. An output port has no start value, so keep the count in a signal
  and drive the port from it. `Bit` still starts at `'0'`, `integer` at 0 and
  `Bool` at `false`. NVC reports the same for the twin in
  `tests/mirror/logic_vector_initial`.
- **`unsigned` and `signed` convert only where it is written** (owner,
  2026-12-26): `let s: signed<8> = u;` reread the bits, so 200 became -56. It is
  a type mismatch in assignments, initial values, arguments, returns, fields,
  elements and connections, with the edit `signed<8>(u)`. A written conversion
  costs nothing. A concatenation has the type of its parts.
- **A connection compares types as an assignment does.** A port of another
  fixed-point format (`ufixed<4,4>` on `ufixed<4,2>`: 0.5 arrived as 2) or of a
  struct with other type arguments (`[F<integer>; 2]` on `[F<natural>; 2]`) is a
  type mismatch. `Bit`, `Logic` and vectors of them still connect to one another.
- **An `inout` port is a source of its wire from the start, as in VHDL.** What
  an entity drives through an `inout` port starts with what the port starts
  with (`'U'` for a `Logic`), not with what the wire it is connected to is
  declared with: a wire declared `'Z'` between two pads reads `'U'` until the
  pads have run. An `inout` port that its entity never assigns nor hands on
  to an instance is a source too and drives that start value for good, so a
  listener on a `Logic` wire makes it `'U'`: a port that only reads is an
  `in`. It added no driver. NVC reports the same for the twins in
  `tests/mirror/logic_inout_start` and `logic_inout_undriven`.
- **A test is a driver of what it declares, as a VHDL testbench is.** Each
  process of a test that assigns a name of the test, each assignment outside
  a process and each output of an instance connected to the name is a source
  of it. A `Logic` or a vector of it has what they resolve to: two processes
  that write `'1'` and `'0'` give `'X'`, a concurrent `w = 'H';` is a pull-up
  on a wire an instance drives, and a process beside an output is a second
  driver. The write made last stood, and one beside an output was lost. A
  name of a type without `Resolve` has one source: a second is `E-P014`,
  where the result depended on the order of the processes in the text. This
  holds for a name that is one signal and that every process writes whole; a
  struct, an array of signals, a name written in part, given to a function
  that may write it or named by a method of the test, and one whose first
  value is no constant, are as they were. NVC reports the same for the twins
  in `tests/mirror/logic_test_drivers`, `structure_test_is_a_driver` and
  `waits_two_writers`.
- **Clocked drivers of a resolved signal resolve.** Two clocked processes, or
  a clocked process and a concurrent assignment, that write one `Logic` or
  elements of one vector of it are drivers as any others, as in VHDL: each
  holds between its edges and the signal is what they resolve to. This was
  `E-P014` ("registers do not resolve across processes yet"). A type without
  `Resolve` still has one writer. NVC reports the same for the twins in
  `tests/mirror/logic_clocked_drivers`.
- **A driver holds what its process last assigned, as in VHDL.** A process that
  assigns a signal only under a condition (`if en == '1' { bus = d; }`) keeps
  driving the value it assigned last while the condition is false, and the
  value the signal is declared with before its first assignment; beside a
  second driver it gave way to `'Z'` on every run that did not assign. A
  tri-state driver says so: `if en == '1' { bus = d; } else { bus = 'Z'; }`,
  or `bus = 'Z';` first in the process. This holds for a concurrent `if` too,
  which is a driver of its own beside a concurrent `bus = 'Z';`. An element
  of a vector that no process assigns has no driver and keeps the value it is
  declared with; it read `'Z'` once another element was assigned. NVC reports
  the same for the twins in `tests/mirror/logic_held_driver` and
  `logic_partial_driver`.
- **`integer(r)` gives the nearest integer, a half away from zero**, as VHDL's conversion does in NVC: `integer(2.5)` is 3, `integer(-2.5)` is -3, `integer(2.4)` is 2. It dropped the fraction. The same holds in a constant, for `natural(r)` (which rounds and is then checked: `natural(-0.4)` is 0, `natural(-0.5)` stops the test), for a vector from a real (`unsigned<8>(100.75)` is 101) and where a real scales a `time` (`3fs * 0.5` is 2 fs, as VHDL's `t * r`). `trunc`, `floor`, `ceil` and `round` of `core::intrinsics` are as they were: **write `integer(trunc(r))` for the old result.** `ufixed`/`sfixed` from a real round as before, now by the conversion itself.
- **`process { clk = not clk after 5ns; }` toggles the clock once**, as VHDL's `process begin clk <= not clk after 5 ns; wait; end process;`: a process runs its statements once, and the delayed write is one write like any other. It ran as a free-running clock. The clock that runs free is the statement outside a process, `clk = not clk after 5ns;`, as VHDL's concurrent assignment (a process sensitive to `clk`); it behaves as before, beside processes, connections and other clocks. **A test that wrote its clock as `clock: process { clk = not clk after 5ns; }` now gets one edge: drop the `process { }` around the statement.**
- **A parameter a function only reads holds the value at the call.** With `fn add(n: integer, v: integer) { n = n + v; n = n + v; }`, `add(a, a)` on an `a` of 10 gave 40: `v` read the variable that the write to `n` had changed. It gives 30. And `fn later(v: integer) { await 2ns; print!("{}", v); }` given a signal printed what the signal had become during the wait; it prints the value at the call. Both as VHDL's parameter of class constant. The copy is taken only where the argument can change during the call: one variable given both to such a parameter and to one whose place the function needs, or a signal given to a function that may wait. Every other argument stays the caller's place, at no cost. A parameter keeps being the caller's place (the signal itself) when the function assigns it, waits on it (`await p == '1';`, `p::event`, `p::old`), calls a method on it, or gives it to a function that does. **A function that polls a parameter over waits (`while done != '1' { await 1ns; }`) no longer sees the signal change: wait on it instead (`await done == '1';`).**
- **A test runs only its own design.** Each test of a file also ran the declarations of every other test and settled their hardware at time zero, so one design that never settles failed all tests of its file, also one run alone by name. Now only the selected test's declarations, hardware and connections run, as a VHDL testbench is elaborated by itself; in a waveform the design of another test stays as its signals are declared. The table `sx_process_owners` is gone.
- **A ranged signal of a design is checked at the assignment**, as a test's own is and as VHDL does: `r = n; r = 3;` with `n` outside the range of `r` stops the test at `r = n`, where the later write in the same delta cycle hid it. The commit no longer checks ranges: `sx.process.check.range` at the write replaces the staged candidate of each ranged signal.
- **`x::old` is the value of `x` before its last change, as VHDL's
  `'last_value`.** It stays until `x` changes again. It was the value before
  the present delta cycle, so a delta cycle after a change it read as `x`
  itself; at the change the two agree, and `clk.rising()` is as it was.
  `x != x::old` is therefore true from the first change on: ask `x::event`
  whether `x` changed. A struct is a signal for each field, so each field of
  `p::old` is the one before that field's own last change, as a record's is in
  VHDL. A vector with metavalues and an enum with a payload are each one
  value, whole also before. NVC reports the same for
  `tests/mirror/old_as_last_value.vhd`.
- **The processes of a test run as those of a VHDL testbench.** Four things
  differed, and a test saw a design that had settled where VHDL shows one that
  has not yet:
  - They start with the hardware, in the first delta cycle of time zero. The
    design had settled before a test began; at its first statement an output
    now holds what it starts with.
  - A `let` of a test, outside its processes, is a signal: a
    write takes effect a delta cycle later, for the design, for the other
    processes and for the writer. Each write settled the design at once, so
    `p = '1'; p = '0';` was a pulse (it is one write now, the last), and what a
    process read of another's write depended on which ran first. A `let`
    inside a process and a `static let` are variables, read at once, and so is
    a `Vec` or `String` of the test, which VHDL has no signal of.
  - `await <time>` that ends where an edge is due runs in the first delta cycle
    of that time: the clock has changed, what it clocks has not. The hardware
    settled first.
  - `await <condition>` waits before it tests: a condition that holds already
    is waited for until something it reads changes (with `for <time>`, until
    the timeout). It went on at once.

  A test therefore waits (`await 1ns;`) before it reads the design at time
  zero and between a stimulus and its check, and reads a register away from
  the edge, as a VHDL testbench does. The result of an entity method called
  from a test is still read once the design has settled. NVC reports the same
  for the testbenches of `tests/mirror/tests_as_vhdl.vhd`. A waveform shows
  no value between two writes without a wait, and stimulus written at time
  zero is what it holds at `#0`.
- **A process goes on after `await` in the delta cycle that met its edge or
  condition**, as a process of VHDL does after `wait until`. It went on once the
  design had settled, so after `await clk.rising();` it read a register after
  that edge; it now reads the value from before it, and what it writes next is
  sampled at the edge after. A test that reads a registered value right after
  an edge waits for it (`await clk.falling();`, or one edge more).
  `await … for <time>` does the same and still disarms its timer. NVC reports
  the same for the design of `tests/mirror/await_in_its_delta.vhd`. The process
  ABI is 27 (`sx_runtime_await_met` replaces `sx_runtime_settle_await`).
- **A `struct` newtype has only the operators and comparisons it defines or
  derives.** `a / b` on `struct Celsius(signed<8>);` divided the raw words (126
  for -3 / 2). It is E-P003 now, with the edit that derives the operator;
  `type Celsius = signed<8>;` still has everything of its base.
- Connecting `integer` to `natural` is a type mismatch also with a range, behind
  an alias or in a struct.
- In a test, assignments outside processes are concurrent, unless another
  statement such as `await` also stands there; two that drive the same bits are
  E-P014. An instance placed in an array slot in a process or under a run-time
  `if` is E-P020; it was connected wrongly or not at all.
- **The instances of an entity run one copy of its code.** The processes of the
  instances shared a body, but each had an entry of its own that LLVM filled with
  that body again: 2,000 functions for 1,000 counters. They share the entry now
  (`sx.process.run.N`), which the scheduler hands the signals of the process it
  runs (`sx_process_contexts`). A processor guesses a call with two targets right
  and one with 2,000 wrong: 1,000 counters take 16.5 ns a counter and clock cycle,
  from 49.8. A process entry of the runtime ABI takes that list as a second
  argument.
- **A signal that is assigned the value it has is not listed for the commit.**
  The commit would find it unchanged; half of what a design stages is that. The
  last write of a delta cycle still counts, and a ranged signal is checked as
  before. A chain of 16 stages takes 243 ns a step, from 279, and one of 64 takes
  773, from 1,353.
- **The scheduler runs a plain process plainly.** What a test knows of a process
  is one record (`sx_process_state`), all zero for hardware of the running test
  that may run: the loop over the ready set calls it and looks at its status, and
  a wake-up sets its bit. Every other process takes the tests it took. Whether
  hardware is ready and whether an event is due are asked when they can matter,
  not in every delta cycle. No delta cycle moved: the corpus prints the same and
  its waveforms hold the same values.
- **A call evaluates every argument once, in source order, before its body**,
  however it is compiled, and a `let` runs where it is written, used or not, as in
  Rust: `pick(z, 7 / z)` with `z` 0 always stops. `and`, `or`, `nand` and `nor` of
  `Bool` and `Bit` still skip a right operand the left one decides, and an arm
  that is not chosen does not run.
- **A constant that divides by zero is an error for vectors and fixed point**, as
  for `integer`: `const Q: unsigned<8> = d(4, 0);` was 0.
- **A `time` literal longer than a `time` holds is an error** (9223372036854775807fs,
  about 9223 s); `let u: time = 10000s;` was a negative number. A literal that is
  the whole delay of `await` or `after` may still use all 64 bits.
- An impl of an operator trait without its method is an error.
- **A division by zero stops the test on every whole and fixed-point type.** `/`
  and `%` on `unsigned` and `signed`, and `/` on `ufixed` and `sfixed`, gave 0.
  The check is in std (`error!`), as Rust's panic. A divider whose divisor
  starts at 0 stops at time zero: give the signal a value or guard it,
  `if b == 0 { 0 } else { a / b }`. `real` and `float` stay IEEE-754.
- **`integer` overflow stops the test**, as VHDL's does: `+ - *`, a negation,
  the least `integer` divided by -1, and `time`, which is counted in one. They
  wrapped before. `unsigned` and `signed` wrap as they did. The check is left
  out where the operands' ranges show that the result fits.
- **A number stored in an `unsigned` or a `signed` must fit.** `let u:
  unsigned<8> = n;` stops the test when `n` is 300 or -1; it kept the low bits
  before. A decimal literal that does not fit is a compile error (`let s:
  signed<8> = 200;`), a hexadecimal or binary one is a bit pattern. A written
  conversion, `unsigned<8>(n)`, keeps the low bits; `rand()` fills a vector as
  `unsigned<16>(rand())`.
- **`integer(s)` of a `signed` is its number**, -5 where it was 251. `integer(v)`
  and `natural(v)` stop the test when the result does not have the number `v`
  holds. `integer(x)` of an `sfixed` still reads the raw word.
- A hexadecimal or binary literal stored in a `real` is its number; it was 0.
- A loop over a vector goes over the elements it had when it started, as over an
  array: `for b in v { v = not v; }` saw the changed bits.
- **An integer literal must fit its type.** A decimal outside `integer`, or any
  literal above 2^64 - 1 for `natural`, is E-P003 instead of wrapping. A radix
  literal of up to 64 bits is a bit pattern: `0xFFFF_FFFF_FFFF_FFFF` is -1 as an
  `integer`.
- **Builds are faster:** about 25 ms less for a small test, and import
  rewriting, attribute reads and generic impls no longer grow quadratically (a
  library of 400 entities with one used: 550 to 280 ms).
- **`[]` on an unconstrained array nests** (#100): `integer[][]` is an array
  of `integer[]` and `string[]` an array of strings; a sized index still
  fills the range (`string[5]` is `Char[5]`).
- **Conversions are constructors** (#60, #65): `real(x)` replaces
  `to_real()`, and the `Widen` trait is gone; promotion goes through `From`.
- **Faster compiles** (#36, #37, #78, #80, #82, #88, #101, #102): borrowed
  rather than copied lowering data, shared select arms and companions, pure
  values shared across blocks, and an operand's unknown test built once per
  driver. x86_64 objects target x86-64-v2 (SSE4.2, POPCNT). The corpus's
  slowest test went from about 80 s to 6 s; the corpus compiles in about
  80 s instead of 95 s.
- **Faster simulation** (#103): the per-delta commit copies and clears state
  planes in bulk and touches written signals only (benchmark 1.08 → 0.75 s,
  1.42 → 0.75 s with `bitpack`).
- **`sioxc` runs on a 1 GiB stack** (#81), and a parse that exceeds the
  nesting limit reports one error instead of a cascade.
- **Nominal arrays no longer require a `Vector` marker trait.** A declaration
  such as `struct Word(Logic[])` now inherits its array representation directly
  from `Logic[]`; derived nominal families retain that representation and
  constrained blanket array impls without `impl Vector`. `unsigned` and
  `signed` remain ordinary std types whose different arithmetic comes from
  their operator impls.
- **`third_party/libfst` is a git submodule** rather than a vendored copy, so
  the pinned upstream revision is recorded by git instead of by a README, and
  updating it is a pointer change. Clone with `--recursive`, or run
  `git submodule update --init --recursive`; the build stops with that command
  named if the submodule is missing. Note that because the sources are embedded
  at compile time and `cargo package` excludes submodule contents, publishing to
  a registry would need this reverted or replaced.
- **Waveform output is now `-o <path>` on the generated test executable**,
  replacing `--vcd`/`--fst`. The format follows the path's extension: `.vcd`
  (any case) writes VCD and anything else writes FST, so FST is the default
  without naming it. `--output=<path>` and `-o<path>` are equivalent, and
  passing `-o` twice with one of each extension still writes both.
- **Structs now retain namespace identity through execution and privacy checks.**
  Separate modules may declare equal struct leaves without merging their
  fields, widths, layouts, defaults, constructors, constants, inherent
  methods, or field/method visibility. Qualified and imported associated
  calls resolve through the owning declaration; native aggregate storage and
  hardware lowering preserve the selected type, including when a user struct
  shares a standard-library vector type's leaf.
- **Enums now retain namespace identity through simulation output.** Separate
  modules may declare equal enum and derived-enum leaves. Qualified variants,
  inherited discriminants, representation widths, first-variant defaults
  (including defaults nested in aggregate fields), native comparisons/formatting,
  and VCD/FST symbol metadata remain tied to the selected declaration. A user
  enum sharing a standard enum's leaf remains distinct; output type names
  qualify only when leaves collide.
- **Type aliases now retain namespace identity through execution.** Separate
  modules may export equal alias leaves, including equal multi-hop chains, and
  qualified uses keep the selected width, range, scalar kind, native function
  semantics, and foreign ABI classification. Declaration-cycle detection now
  follows resolved declaration identities instead of a crate-wide leaf graph.
- **Entities now retain namespace identity through roots and output.** Separate
  modules may declare equal entity leaves without a duplicate error. Colliding
  roots use qualified tree/IR/waveform paths, native tests use injective C
  symbols and qualified filters, and a bare ambiguous `--top` is rejected in
  favor of an exact qualified entity name.
- **Module constants now retain resolver-backed namespace identity.** Equal
  constant leaves may coexist in different modules and resolve correctly in
  declared-type checking, constant functions, widths and ranges, IR folding,
  and generated native tests. Implementation constants remain lexical to their
  owning `impl`; qualified module range constants no longer collapse to a
  zero-width signal.
- **IR now owns concrete recursive source layouts.** `Design::source_layouts`
  persists nominal structs/views with view-field directions, substituted nested
  fields, ordinary and packed arrays with written ranges, scalar domains, and
  ranged numeric constraints for aggregate roots and every leaf. Testbench
  locals retain layouts without becoming hardware signals. Signal storage
  flattening, range/index lowering, native aggregate materialization, and LLVM
  leaf sizing consume that language-neutral tree instead of repeatedly walking
  AST declarations; recursive bit-width and leaf-count queries use checked
  arithmetic, and validation rejects stale signal widths that disagree with a
  persisted leaf. The native emitter's remaining nominal struct index stores
  field names only for positional source syntax without a concrete value path.
- **Foreign C declarations now enforce their implemented scalar ABI.**
  `real`, `integer`, and packed numeric values up to 64 bits remain supported;
  generic, void, character, aggregate, and multiword signatures now produce an
  E-P003 diagnostic before lowering instead of risking dropped effects,
  invented layouts, or truncation. Extern signature types are resolved like
  ordinary function signatures, including nominal and aliased names. Native
  contract tests exercise direct testbench, combinational, clocked, signed,
  real, and mixed-argument calls.
- **File input is one typed construct, `read<T>`.** `read<string>` decodes
  UTF-8, `read<integer>` reads raw little-endian binary, and packed numeric
  requests such as `read<unsigned[16]>` reuse the integer path and ordinary
  conversion. The old split `read(path)` / `read_to_string(path)` surface has
  been removed. Scalar and array destinations work in compile-time ROM images
  and native testbenches, including values wider than one ABI word.

### Fixed
- **A process of a test drives the parts of a vector that it assigns.** Where two sources shared an
  element of a vector, and one of them assigned only a part, the last write won. They resolve now, as
  in an entity and in VHDL: with `'1'` from an output on `b[1]`, `b[1] = '0';` gives `'X'`, and `'Z'`
  gives `'1'`. Where the type has no `Resolve` it is E-P014.
  The same holds for the fields of a struct and the elements of an array. An
  `inout` port may stand beside processes that assign what it is on, which was E-P008.
- **A port connected to a signal of a labelled block works in a test**: with
  `b: { let s: integer = 1; let e: Sub = { .a = s }; }` the instance read 0, without a message.
- **A number that one of several drivers of an `unsigned` gives is no metavalue.** `p = 5;` in an
  entity whose `inout` port `p` is connected to an element of an array or a part of a vector drove
  `XUXU`; it drives 5.
- **An instance that a generate declares can be connected after its declaration**:
  `for i in 0..3 { let e: Sub; e.a = x[i]; y[i] = e.y; }` connects as the elements of an array
  of instances do, in a test and in an entity, in loops and `if`s with and without a label. It
  warned that `a` has no connection (W-P012), and then had no native code. A signal that the
  generate declares can be what it is connected to, and the W-P012 of a port that a generate
  does forget is there as before. An array of instances that a generate declares is E-P017 at
  its line, not an internal message.
- **A VPI tool sees the number of an enum's value that the source gives.** With
  `enum Mode { Idle, Load = 5, Run }` cocotb read `Load` as 1, and refused a write of 5.
- **An `inout` port on an element or a slice drives it.** `.pin = bus[1]` only read `bus[1]`:
  what the port drove was lost without a message. It is now one more source of that part, as in
  VHDL. A test may declare such a net too, whole or in part, and drive it by assigning the whole
  name; that was `E-P008`. A test that writes only a part of a net on an `inout` port still is.
- `v = v + 10; v = v + 10;` of a variable in a process no longer warns that the first
  assignment has no effect (`W-P014`): the second reads it.
- **A number beside a vector is worked out as a number first**, then wraps or is
  compared: `a - integer(s) / (n + n)` was 128 for 29; an `integer` product past 64
  bits beside a long vector stops the test (it was 0).
- `unsigned<1>(l)` keeps an unknown element; a comparison with an unknown element
  is false also beside a function call.
- Conversions between vectors, `ufixed`, `sfixed` and `real` past 64 bits keep all
  their bits; `unsigned<16>(b.count_ones()) xor e` keeps its upper bits.
- Constant functions convert between numbers and vectors.
- **Numbers keep their own range and sign**: an `integer` in a test with one
  `integer<0..15>` no longer reads -23 as 2^64 - 23; `{:x}` of an `integer<-3..4>`;
  a negative `integer` beside a vector longer than 64 bits.
- **A called function sees the unknown bits of its vector arguments**, as an inlined
  one does: `integer(v)` of `"1X0Z01HL"` was 134 when called.
- **An input port can no longer be written** through a concatenation, an instance's
  output, a function or a method.
- **Variants with data match inside a tuple and beside `|`**: in hardware
  `S::A(x) | S::B(x)` read B's field for an A; `(Some(1), '1')` never matched.
- **Refused where they gave a wrong value**: `-` of what is no number, numbers read
  from text (`integer("12")`), numbers without a width in a concatenation, a bit-pattern
  `match` with a gap.
- **Constants agree with running code**: `unsigned + signed`, `u < -5`, `x"FB"` beside
  a `signed<8>`, a constant vector in `{}`, `(1 << 63) % -1`.
- `integer<0..15>(x)` lowers; a constant payload enum can be matched; `sfixed<70, 3>`
  of a `float` is right.
- **What the backend cannot build is E-P017 at its line**, not an internal message.
- **Nested macro calls and long operator chains compile quickly**: 16 nested calls in
  0.4 s (3.2), 800 operands of `and` in 0.7 s (9.2).
- **Two debug builds of one program are the same**: what branches save for the
  debugger was joined in a random order, so `-g --emit llvm-ir` differed from run
  to run for some float programs.
- **An array in a concatenation joins as its elements.** A `[Logic; N]` or
  `[Bit; N]` part joined as its stored codes (`{ x, y }` with `x = '1'` and
  `y = "01"` gave 001), and a single `Logic` lost its metavalue (`{ l, l }` with
  `'Z'` gave 00). A concatenation may be a port connection, a signal's initial
  value and the value of a `ufixed` with a fraction.
- An array value can be written to a port of type `[T; W]` with `W` a parameter.
- Character and bit-string parts of a concatenation count as bits:
  `let a: unsigned<4> = { '1', '1', '1', '0' };` was 0.
- A `[Bit; N]` on a `[Logic; N]` port of a design arrived as garbage, and a process
  local of a user vector with a parameter (`g: Gray<8>`) read wrong elements.
- `ufixed<8, 0>(u)` and `sfixed<8, 0>(s)` keep metavalues and the bits above 64.
- A written conversion may be a signal's initial value in a design
  (`let i: signed<4> = signed<4>(U);` was E-P021).
- A user's `Assign` between two vector types runs; the bits were copied.
- **`let l: [Logic] = u;` with a vector `u`** ended the test with "invalid runtime
  string handle". The array is as long as the vector.
- **An `inout` port that nothing drives, as a wire's only source,** ended the
  compiler with an internal error.
- **A port of an instance picked at run time** (`c[sel].q`) could not be compiled
  where a vector port of that instance had its own metavalues ("no native
  lowering for this process code yet").
- **A vector used as an index is its number, as `integer(v)` gives it**: with a metavalue in it the word 0, as VHDL's `mem(to_integer(addr))`. `mem[addr]` with an `addr` of `"X1"` read word 1 and `mem[v] = 99` with a `v` of `"1X"` wrote word 2, from the value bits alone, where `mem[integer(addr)]` read word 0; a test and a design alike. An index vector that cannot hold a metavalue costs what it did.
- A plain write to a signal of a test that its process also writes with a delay is a write of no delay on the same waveform, as `x <= 7;` is `x <= 7 after 0 fs;` in VHDL: `x = 1 after 5ns; await 1ns; x = 7;` deletes the write for 5 ns (both showed), and `x = 7; x = 1 after 5ns;` in one step never shows the 7, by the inertial rule (it showed for 5 ns). So `rst = '1'; rst = '0' after 12ns;` without an `await` between them no longer gives a pulse, as in VHDL. Other plain writes are written as before.
- A delayed write with a negative delay (`x = 1 after b - a;`) is an error where the assignment is made, as in VHDL and as a negative `await` already was: the test fails with "`after` was given a negative time" and the line of the write, and the process does not go on. The write was dropped silently. A literal delay is scheduled as before, with nothing tested.
- `rotate_left` and `rotate_right` of `unsigned` only move the elements, as numeric_std's: a vector with a metavalue came out all `'X'`, and a weak `'L'`/`'H'` as `'0'`/`'1'`, because the two halves were added.
- `integer(v)` and `natural(v)` of an `unsigned` or `signed` that holds a metavalue give 0, as numeric_std's `to_integer`: each metavalue was read as `'0'` and the other elements kept, so "01X1" was 5 and a memory read at address "1X" read word 2. A vector that cannot hold a metavalue is read as before, with nothing tested.
- A vector compared with an `integer` compares the numbers, as numeric_std does: `u < n`, `n == s` and the other comparisons no longer cut the integer to the vector's bits first, so 200 in an `unsigned<8>` is less than 300 and is not 456, and 100 in a `signed<8>` is no longer both equal to 356 and greater. A metavalue in the vector still makes the comparison false. A constant must fit the vector's bits as before.
- A real literal may have an exponent, as in Rust and VHDL: `1.5e3`, `2.5e-1`, and `1e3` (a real too); a unit may follow (`1.5e3ns`). It was "unknown literal suffix `e3`". An `e` with no digit behind it is still a suffix, a hex digit `e` a digit, and an exponent of more than four digits is an error.
- `Bit(l)` of a `Logic` or a `ULogic` and `Logic(b)` of a `Bit` convert, as the language documentation writes them: std has the `From` implementations, `Bit(l)` as std_logic_1164's `to_bit` (`'1'` for `'1'` and `'H'`, `'0'` for every other value) and `Logic(b)` as `to_stdulogic`. Both were "no conversion" (E-P003).
- `m::event`, `m::old` and the other attributes of a port or a field `m` are read in a module that is named `m` too; the read was taken as a path into the module ("unknown value `m::event`").
- **A written parameter given a test's signal reads the signal.** `fn f(n: integer, v: integer) { n = n + v; n = n + v; }` called on a signal of a test added `v` twice: the call ran as a body over a copy of the signal and read its own write back. It reads the signal's value, which stays until the next delta cycle, as the same statements in the process do and as VHDL's signal parameter does; such a call is expanded where it stands.
- **A signal of a generate block connects to an instance of that block.** `let m: integer;` in the body of a generate `if` or `for`, connected to a port of an instance declared in the same body (`let s1: Dbl = { .a = a, .y = m };`), did not build ("cannot generate native code" or "no native lowering for this process code yet"). Such a `let` was a signal only when a process of the body used it; a port connected to it makes it one too, named as the generate's other signals are.
- **A test connects a port to one element of a vector.** `.a = v[2]` or `.y = v[0]` on an instance in a test, with `v` a `[Bit; N]`, a `[Logic; N]` or an `unsigned<N>` (also as a field of a struct or an element of an array), did not build ("no native lowering for this process code yet", at the `let` of the vector). The element has no storage of its own to bind the port to; the connection is now an assignment between the port and the element in the same delta cycle, as that of a slice is.
- **Two array slices compare.** `a[0..1] == a[4..5]`, `a[2..3] == [20, 30]` and `[k, 30] == [20, k]` in a process did not build ("no native lowering for this process code yet", at the first statement of the process): a comparison of two element lists found no frame to compare them in. They compare in the frame of their type.
- **A test reads the event and the old value of a part of its signal.** `xs[0]::event`, `xs[0]::old`, `p.a::event`, `p.a::old` and `await a[1]::event;` in a process of a test did not build ("no native lowering for this process code yet"); they are the signal's event and that part of its old value, as in a design.
- **A design write through an index out of range stops the test.** `r[k] = d` in a process of a design, with `k` outside the array's labels, wrote nothing and went on; it fails at the statement as a read with that index does, and as a write in a test did (language 3.23).
- **A port has one connection; a further read of it is an assignment.** `tap = s1.y;` beside `.y = m` made `tap` another name of `m`, a delta cycle early; it is `tap <= m` now, as is a read of an input (`x = inst.a;`). Ports of an element of an instance array wired one by one (`st[0].a = a; y = st[0].y;`) are connections as on a plain instance, where each cost a delta cycle.
- **`d::old` of a design input starts with the value its test declares.** A test's `let x: integer = 5;` connected to an input `d` gave `d::old` 0 until `x` changed; it is 5, as `'last_value` of a port is that of its actual. The values all signals hold once the declarations have run are their values before.
- **Numbers of different ranges convert where they are connected or assigned.**
  A negative number of a ranged type keeps its sign when it is written to a wider
  `integer` signal (-4 became 252) and through a port of another range (-3 arrived
  as 5), and a value outside the destination's range stops the test at the
  connection. A test's variable may be connected to a port of another range
  (`let step: integer` on `step: integer<0..5> in`); it was "no native lowering".
- A test can connect elements of an array, and parts of an array of structs, to
  ports of another range.
- A struct copied to one whose numbers have another range (whole, by element, into
  a local, nested, in a tuple, an `Option` or a payload enum) is converted and
  checked field by field. A write of one variant of a payload enum is no longer
  range-checked as another variant's payload.
- Whole arrays of numbers or structs with different ranges are converted and
  checked element by element; arrays of structs took wrong values silently.
- A port connected after its instance's declaration (`e.step = step;`) follows its
  source in a test, and takes no delta in hardware.
- The range of a `natural<lo..hi>` is checked; a `natural` above 2^63 - 1 is
  reported without a sign.
- `G<W>(x)` in a generic body builds a generic newtype; `G<8>(-9) / G<8>(2)` uses
  `G`'s own operator, and a range pattern on a newtype uses its own order.
- **A pattern's name that is a variant or constant in scope matches it**, as in
  Rust: `Some(Idle)` after `use self::State::Idle` took every `Some`, because
  `Idle` was read as a new name. `LIMIT => ..` matches the constant's value; a
  parameter or local of the name still binds.
- **`let x: integer = x + 1;` reads the outer `x`.** In a process it silently
  read the new variable's default value: a port holding 4 gave 1. A name read
  above its only declaration is "unknown value".
- No lint is reported in `std` or in code the compiler wrote when `std` is
  stored: `Some(3)` gave an `incomplete_struct_literal` warning in
  `<sum types of core::option>`.
- A tuple type may hold applied types as a generic argument:
  `Option<(Option<integer>, integer)>`.
- A macro of another module can `match` on a call.
- **A newtype's constructor is as wide as the newtype and converts as its base
  does.** `W(1)` of `struct W(unsigned<8>)` was one bit wide, so a selection
  between it and another `W` was cut; `S(x)` over `signed<8>` took the bits of a
  negative `signed<4>` (-3 became 13), and `FX(1.5)` over `sfixed<8, 4>` was 0.
  A conversion of a newtype's value to another type goes through its base too:
  `integer(s)` of an `S` holding -3 was 253.
- Functions, methods and operators may call each other in a cycle, over vectors
  too. An operator on arrays runs each element's own body.
- `Some(None)` in a `match` takes only an empty option; it took every `Some`.
- An index known to be out of range and used twice, as in `a.swap(0, 7)`, stops
  the test at its line; it had "no native lowering".
- `now()` after a wait past what a `time` holds stops the test; it was negative.
- An index known to be out of range in a `#[track_caller]` function, as in
  `a.swap(0, 7)` in hardware, is reported at the call; it was reported inside
  core. `-9223372036854775808fs` is accepted as the least `time`.
- A `time` literal past its 64 bits (`99999s`) is an error at the literal; it had
  "no native lowering".
- **An operator runs its own body, whatever is in it.** One that checks, prints,
  loops or assigns a local was replaced by the built-in operation, without a
  word, unless its operand was a struct. Only the operator's own body still
  means the built-in one by its symbol.
- A check in an arm of a `match` on logic vectors counts only where the arm is
  chosen: `match z { 0 => vv[1], _ => vv[i] }` stopped at `i`.
- **`-g` builds:** a call that returns an array of logic vectors keeps its
  metavalues, and a generic result narrower than its arguments builds.
- **`-g` with an enum with payloads** no longer stops the compiler when a function
  or method takes one, and the debugger shows its active variant.
- **`float<128, 112>(1)`**: a number converts to a float format wider than 64 bits
  again, and one of 64 bits or more converts to any format; both stopped the test
  with an `integer` overflow.
- A check in a branch known not to run could stop the test in the place of
  another such branch's: all of them had the constant 0 for a condition.
- **`-g` builds evaluate what other builds do.** The right operand of `and`/`or`,
  and an argument of a function run in place, stops the test only where it is
  selected: `z == 0 or 7 / z == 1` failed with a division by zero.
- A local copy of a vector that the entity drives keeps its metavalues, and a
  constant table used as an index (`z[V[k]] = x`) is no false E-P014.
- **Initial values that were "not a constant".** A struct literal may leave out a
  field of any type (`unsigned<16>`, a ranged integer, a struct, an enum), which
  then starts as an unset signal does; `Some(5)`, `None` and a generic struct are
  initial values too.
- **Ranged numbers inside a value.** `{:?}` of a struct or array holding one
  compiles, and those of an unset array of structs start inside their range.
- **Widths inside functions.** `x + y < 0`, `(x + y) >> 1` and `not max` of packed
  numbers were computed at the wrong width.
- `#[derive(Eq)]` and `#[derive(Ord)]` work on a struct with private fields.
- **A failed check has no effect outside the process.** A division by zero, an
  index or value out of range or a conversion that does not fit stops the
  process before the statement prints, reports or calls C; `print!("{}", 7 / z)`
  printed 0 first. A failure in a `for` bound or an `await` time was lost, and
  the test passed. The message of an assert that holds is not checked.
- **A library means the same in every program.** A custom operator's word is
  reserved only in files that see the operator, and derives, hardware statics,
  `?`, generates, entity methods and builtin paths read names in their own
  module. Another module's `const N` could make a derived `==` compare too few
  elements.
- **Hardware copies a payload enum** with several payload variants again
  (`q = d`), in structs, arrays, registers, functions and ports, with its
  metavalues.
- **Waveforms show 0** in the payload fields of a variant that is not active,
  not the active variant's bits, and a test's instance array filled without
  connections (`stage[i] = Cell {}`) has each port once.
- A `natural` compares correctly with literals from 2^63 up.
- Printing a runtime string (`read<string>`) printed nothing (#100).
- A runtime array element write compiled and was dropped (#95).
- Long testbench loops grew the native stack until the test crashed (#94).
- A `From` body with a loop was silently replaced by a raw resize in
  testbenches (#79).
- `string[5]` and an unset `string` local failed to lower in a testbench
  (#100).
- `print!` of a typed local (#39), vector elements holding metavalues (#46),
  a parameter bound to a literal argument (#75), user newtypes as testbench
  locals (#58), integer locals returned as a family (#66), and gaps found by
  the interface libraries (#70, #71).
- **Nested metavalue expressions no longer exhaust compiler memory.** Packed
  logical and arithmetic lowering used to deep-copy an owned operand tree once
  per element at every nesting level, so dirty-vector IR grew as
  `width^depth`; the NVC differential sweep exhausted 8-14 GiB compiler
  scopes. Repeated non-leaf operands are now materialized once as internal
  combinational signals, making the same growth linear. The full 312-row sweep
  builds at about 650 MiB and retains 312/312 parity; synthetic operands stay
  out of VCD/FST waveforms.
- **A register can now be clocked by a derived clock.** A clock divider or
  ripple counter — `if clk.rising() { h = not h; }` then
  `if h.rising() { c = c + 1; }` — used to leave `c` at 0, because `sx_settle`
  ran a single delta and never saw an internally-generated edge. It is now a
  bounded **delta-cycle loop**: combinational logic settles, edges are detected
  (`cur != old`), event blocks run with next-state staging, then `old` advances
  to this delta's snapshot so a change made in one delta becomes an edge in the
  next — each edge firing exactly once. Comb settles before edge detection, so a
  comb-driven clock (a port connection) updates first. Both the JIT and native
  backends share `sx_settle`, so one fix covers both. Independent clocks,
  coincident edges, and cross-domain sampling (already correct) are unaffected.

### Added
- **Native test executables write compressed FST waveforms directly.**
  `--fst <path>` and `--fst=<path>` use the same scheduler-side samples and
  monotonic multi-test timeline as `--vcd`; both outputs may be requested
  together. Hierarchy, arbitrary-width multiword values, real values,
  nine-value Logic mapped to 4-state x/z, and symbolic enums survive the
  format. The generated executable embeds GTKWave's pinned MIT-licensed
  libfst writer and needs no installed GTKWave or `vcd2fst`; integration tests
  decode each file with libfst's reader and compare its timestamps with VCD.
- **A public compiler embedding API now owns pipeline orchestration.**
  `siox::compiler::{Compiler, CompileRequest, SourceInput, Emit}` accepts disk
  files or unsaved editor buffers and returns a presentation-neutral
  `Compilation` with structured diagnostics, partial frontend/IR products,
  typed host failures, statistics, and text/file artifacts. `sioxc` is now a
  thin CLI over this same boundary, while frontend consumers continue to build
  with `default-features = false` and no LLVM dependency.
- **`impl New for T` overrides the uninitialized default; `Logic` powers on to
  `'U'`.** `new()` bodies that are constants now set a type's default (the
  compiler folds `impl New for T` from `op_impls`, no trait resolution needed).
  The std library uses this for the IEEE 1076-2019 defaults — `New for Bit` →
  `'0'`, `New for Logic`/`ULogic` → `'U'` — so an **undriven `Logic` signal
  reads `'U'`** (uninitialized) instead of a plausible `'0'`, on hardware
  signals, JIT testbench locals, and native testbench locals alike. (Also fixes
  a stale 4-value `LogicLit` map in `const_init_bits` missed by the 9-value
  widening.)
- **`Logic` is now the full 9-value IEEE 1076-2019 `std_ulogic`.** Widened from
  the 4-value reduction (`'0'/'1'/'Z'/'X'`) to `'U','X','0','1','Z','W','L','H','-'`,
  with the complete `std_logic_1164` `and`/`or`/`not`/`xor`/`nand`/`nor`/`xnor`
  truth tables and the `resolved` resolution function — all as ordinary impls in
  `std/logic.siox`. **Verified cell-for-cell (333/333) against `nvc`'s
  `std_logic_1164`.** VCD export maps the weak/meta values to 4-state
  (`L/H → 0/1`, `U/W/X/- → x`, `Z → z`). Existing `'0'/'1'/'Z'/'X'` designs are
  unaffected; the uninitialized default stays `'0'` (not the standard's `'U'`).
  (X/Z propagation through *vector* arithmetic is still pending.)
- **Suspicious-comparison lint (`W-P008`).** Comparing an enum-valued operand
  (`Bit`/`Logic`/`Bool` or a user `enum`) to a bare integer literal — `b == 1`
  instead of `b == '1'` — now warns: its values are written as char/variant
  literals, and an integer silently compares the raw discriminant. Numeric
  vectors (`unsigned`/`signed`) are excluded. (It caught a real `ok == 1` in the corpus.)
- **`new` — uninitialized values have a defined default.** Every signal powers
  on to its type's structural default: an enum to its **first variant** (VHDL
  `T'LEFT`, so an enum with a non-zero-based first discriminant defaults to a
  valid member, not `0`), a numeric/vector to `0`, a struct/array field- and
  element-wise. Writable explicitly as `T::new()` / `T()` — the zero-argument
  member of the `T(...)` family whose one-argument form `T(x)` is the conversion
  (§3.28/§3.29). (An `impl New for T` override awaits trait resolution.)
- **VHDL range attributes.** A vector/array exposes its declared index range:
  `::left`, `::right`, `::high`, `::low`, `::ascending` (direction preserved —
  `Logic[7..0]` descending, width-only `Bit[4]` ascending). Important for data
  alignment. `::range`/`::direction` are reserved but not yet lowered.

### Changed
- **An unconnected sub-instance input is a warning, not an error.** A forgotten
  `in` connection was the hard error `E-P005`; under "always initialized, may be
  undriven" (§3.29) it just holds its default value, so it is now the warning
  `W-P012` (still surfaced). `E-P005` is retired. Top-level primary inputs are
  unaffected.
- **`siox-lsp` and the LLVM backend are separate crates.** So the language
  server can build without an LLVM toolchain, the tree is a small workspace: the
  root `siox` crate is the **backend-independent core** (pipeline through IR +
  the simulation kernel + waveform export — no inkwell); `crates/siox-llvm` is
  the LLVM JIT/AOT backend; `crates/sioxc` is the compiler CLI (depends on both);
  and `crates/siox-lsp` depends on **`siox` only**, so `cargo build -p siox-lsp`
  links no LLVM. Backend code is reached as `siox_llvm::…`; the core is `siox::…`.
- **One library, two binaries — no more workspace.** The ten pipeline crates
  (`siox-diag` … `sioxc`) collapse into a single `siox` library whose modules
  (`src/diag.rs`, `src/syntax/`, …) are the same strict top-to-bottom pipeline,
  wrapped by two binaries: `sioxc` (the compiler/simulator CLI, with its native
  emitter as the bin-local `build` module) and `siox-lsp` (the language server,
  frontend-only — currently a skeleton). The layering is now a convention rather
  than crate-enforced. Cross-module references use `crate::<module>` inside the
  library and `siox::<module>` from the binaries/tests. `cargo run -p sioxc`
  becomes `cargo run --bin sioxc`.
- **LLVM is permanent — the `llvm` feature is gone.** LLVM/inkwell was an
  optional, default-on feature (with a `--no-default-features` frontend-only
  build); it is now an unconditional dependency, so building siox always needs a
  matching LLVM toolchain. Removed the feature, all `#[cfg(feature = "llvm")]`
  gates and their frontend-only fallbacks, and the separate CI frontend-only
  build step.
- **`::len` and `::width` unify into `::length`.** For a flat vector the element
  count *is* the bit width, so the two collapse into one VHDL-style `::length`
  (an array *of* vectors still distinguishes them: `tab::length` counts
  elements, `tab[0]::length` the bits of one). `self::width` in operator impls
  becomes `self::length`; std, all three evaluators (IR/runner/native), and the
  corpus migrated.
- **Connection/struct blocks have two forms, not three.** The bare `.field`
  name-shorthand (`{ .clk, .rst }`, meaning `.clk = clk`) is removed. A `.field`
  now always takes a value — **explicit** `{ .clk = clk, .rst = rst }` — or drop
  the dots for **positional** `{ clk, rst }` (bound by declaration order). This
  applies to both instance connections and struct literals.

### Removed
- **The interpreter (`siox-sim`) is gone — the LLVM JIT is the only engine.**
  The delta-cycle interpreter had been the differential oracle and a >64-bit
  fallback; both are retired. Dropped the crate, the `interp` feature, the
  `--backend`/`--slot` CLI flags, and the interpreter fallback in `siox test`.
  The frontend still builds without an LLVM toolchain (`--no-default-features`),
  but then `siox test` has no engine to run. The old JIT-vs-interpreter
  differential harness became `siox-llvm/tests/jit.rs` — LLVM-only behaviour
  tests asserting golden values (captured from the interpreter before removal,
  so coverage is unchanged). CI now installs LLVM 22 and runs the real backend.

### Changed
- **Bit-vector types name their real family in diagnostics.** A width mismatch
  on `signed[8]` now says `signed[8]` instead of a hardcoded `unsigned[8]` (both `EType`
  in elaboration and `Ty` in the checker carry the family for display).

### Fixed
- **Generic type parameter shadowing an entity name no longer loops forever.**
  `let s: T` in `impl Buf<T>` is data (the bound type), not an instance of a
  same-named entity `T`; elaboration and IR lowering both stopped treating it as
  a recursive instance (with a defensive cycle guard in lowering).

### Added
- **Richer `match` + compound assignment.** `match` may be used in value
  position (`let y = match op { Add => a + b, _ => a };`); arms may list
  alternatives (`S::A | S::B => x`) and match integer literals / inclusive
  ranges (`0..9 => ..`, `100 => ..`). Compound assignments (`x += e`, `-=`,
  `*=`, `/=`, `&=`, `|=`) desugar to `x = x <op> e` — handy for clocked
  accumulators. All work in hardware and testbench stimulus on every engine.
- **Generics with type parameters.** A struct (`Pair<T>`), entity (`Reg<T>`,
  `Buf<T>`), or bus (`Stream<T>::Source`) parameterized by a *type* now
  specializes to its type argument: `Reg<unsigned[16]>` gives its `T`-typed ports
  and internal state width 16. Resolve binds the type parameter for the impl
  body, the checker treats it as opaque, and IR lowering substitutes it into
  each signal's type. Works on all three engines.
- **Bus modes** (spec 3.19) — a directional view over a struct
  (`bus: out Stream::Source`, with `impl out Stream::Source { out valid; in
  ready; }`) flattens to per-field leaf signals whose directions come from the
  mode, so a ready/valid interface wires up with valid/data flowing Source→Sink
  and ready flowing Sink→Source. Works on all three engines.
- **Custom operators.** `impl custom<"sym", Rhs, Ret> for T` with
  `#[precedence = N]` declares a user-defined operator in library source; the
  four-value `Logic` truth tables (`xor`/`nand`/`nor`/`xnor`) and examples like
  `unless`/`^^` are defined this way, and the scalar hierarchy is a clean
  `Bit → ULogic → Logic` derivation chain.
- **Derived types inherit their base array's size/range.** A nominal derivation
  reuses the base representation, so `struct Byte : Logic[8]` is 8 bits and
  `struct Word : Logic[31..0]` is 32 — the width now flows to signals and
  testbench locals on all three engines (previously such a type was width 0,
  unmasked). Recognition is **transitive**: a field-less struct deriving from
  another vector family (`struct Byte : unsigned[8]`) is itself a numeric vector,
  inheriting the base's width and operators.
- **Strict assignment widths.** Assigning a signal to a target of a different
  width is now an error (`E-P003`) — including widths that only become concrete
  after elaboration substitutes a parameter (`unsigned[W]`), which the type checker
  can't see. Only direct references (name/field/element/slice/concat) are
  checked; arithmetic is exempt (results are not auto-widened — overflow wraps,
  and a different width is an explicit `resize`), so `sum = a + b` still works.
- **Composite `inout` ports.** A struct- or array-typed `inout` port aliases
  each flattened leaf (`bus.hi`, `pin[0]`) onto the matching leaf of the shared
  net, so every leaf's parallel drivers fold through `Resolve` independently —
  the bidirectional model that already worked for scalar/vector inout, now
  per-leaf for composites.
- **Method calls.** `recv.method(args)` (spec 3.20) now works in hardware: the
  impl method's body inlines during IR lowering — `self` binds to the receiver,
  parameters to the arguments, and the receiver type propagates so operators in
  the body dispatch on the concrete type — so the interpreter, JIT, and native
  engines all see the same primitive tree. Resolves inherent (`impl T`) and
  trait (`impl Tr for T`) methods in two forms: value-returning methods
  (`a.cmp(b)`, `p.sum()`, branching on `self`) inline to a value and are typed
  as the method's declared return type, and statement methods (`s.send(v)`
  whose body drives `self.valid`/`self.data`) inline as drivers on the
  receiver's fields. Method calls also work in **testbench stimulus** on all
  three engines — the evaluator inlines the body, resolving the receiver type
  from the local's declaration — so a struct-typed testbench local can drive a
  DUT through a method result. The native `--no-run` binary materializes an
  unconnected struct-typed testbench local as one C local per field, at parity
  with the interpreter and JIT.
- **Fix-it help when a string literal is used as a value.** A double-quoted
  `"…"` is a `string` (a `Char` array), so using it where a single value is
  expected (`let s: Logic = "0"`) or to build a logic/enum array (`"01"`) is a
  type error. The message now carries targeted guidance: a scalar target points
  at the character literal (`'0'`, an enum variant), a vector target at the
  bit-string literal (`b"…"`), and an array target at element values
  (`{'0', '1', …}`). Assigning a string to a `Char` array stays correct.
- **Instance arrays and sub-instance port access.** An instance's ports are now
  readable as `<inst>.<port>` (`b = s.y`), so an output may be left open at
  construction and read directly — only `in` ports must be wired. Building on
  that, `let stage: Sub[N]` declares an array of instances, constructed
  element-wise (`stage[i] = Sub { .. }`, typically in a generate loop) and
  indexable from anywhere (`stage[i].port`). Works on all three engines.
- **Combinational-loop lint (`W-P010`).** A combinational signal whose value
  depends on itself with no register in the path (a zero-delay cycle with no
  settled value) is flagged at compile time — the simulators otherwise stop it
  at an arbitrary point.
- **Symbolic enum values in VCD waveforms.** A named enum (an FSM `State`,
  `Bool`) dumps as a VCD `string` variable, so a waveform viewer shows `Idle`/
  `Run`/`false`/`true` instead of a raw discriminant. Logic scalars keep their
  native `0/1/z/x`.
- **`sioxc test <dir>`** runs every `.siox` file in a directory (sorted), each
  under its own header, then prints an aggregate line; the exit code is nonzero
  if any file failed. A file with no `#[test]` entity reports zero tests rather
  than failing.

### Fixed
- **Struct/array testbench-local writes are no longer silently dropped.** A
  field write on a struct-typed testbench local (`let p: Pkt; p.a = 10;`) fell
  through the testbench store and vanished; the field now persists and reads
  back. (This also unblocks testbench method calls on such locals.)
- **Possible-latch lint no longer flags an if/else mux.** A combinational
  signal assigned in both the `if` and the `else` branch is fully covered and
  is no longer reported as an inferred latch (`W-P002`); a signal assigned only
  under an `if` with no covering `else` still is.
- **Module `const`s now resolve in testbench expressions.** A bare `const`
  reference (`HIGH`, a user const) evaluated to `0` in the testbench evaluator —
  correct only for consts that happened to be zero (`LOW`). Now collected to a
  fixpoint (literals, logic chars, enum variants, other consts, const-fn
  arithmetic) and resolved on the interpreter, JIT, and native binary.
- **File reads are now source-relative.** `read<T>`/`exists`
  resolve a relative path against the `.siox` file's own directory (like
  `include_bytes!`), not the process working directory, so a program that bakes
  in a data file works no matter where it is compiled from. Absolute paths are
  unchanged. Applies to compile-time bakes, the interpreter/JIT runtime, and the
  native binary's `exists`.

### Changed
- **No dedicated `Clock` type.** A clock isn't a distinct type — any `Logic`
  (or `Bit`) signal is a clock when edge detection (`clk::rising`/`clk::falling`)
  is applied to it. `pub enum Clock : Bit` is gone from `std::logic`, the
  compiler no longer special-cases the name, and `in clk: Clock` ports become
  `Logic`.
- The runnable `.siox` example/conformance corpus moved out of `examples/` into
  a sibling repo, [Siox-lang/siox-tests](https://github.com/Siox-lang/siox-tests).
  CI checks it out and runs it against the freshly-built compiler, so a
  regression still fails the build. The Rust unit/integration tests and the
  differential harness stay in-tree (they exercise crate internals).

## [0.1.0] - 2026-07-12

First tagged release. The full Phase-1 pipeline works — lexer, parser, name
resolution, type/kind checking, elaboration, digital IR, and a delta-cycle
simulator with `#[test]` discovery, `await`/clock timing, assertions, and VCD
output — behind two engines (an LLVM JIT/AOT backend and a delta-cycle
interpreter that doubles as a differential oracle).

### Added
- **Safety lints** — **possible latch** (`W-P002`: a combinational signal only
  ever assigned under a condition holds its old value otherwise) and **unused
  import** (`W-P005`: a `using` name never referenced in its file; std excluded).
  `sioxc check` now elaborates and lowers, so structural diagnostics — these
  lints and the existing unresolved-multiple-drivers error — surface at check
  time instead of only under `test`/`sim`.
- **Struct/array-typed ports across instances** — a bundle port (`in s: Stream`,
  `in v: unsigned[8][3]`) now wires leaf-by-leaf across an instance boundary
  (`.s = link` connects `s.valid`<->`link.valid`, `s.data`<->`link.data`).
  Unblocks ready/valid handshakes and buses between blocks — the shape real
  multi-block designs are built from.
- **`inout` bidirectional ports / tristate buses** — an `inout` port aliases the
  net it connects to (Verilog's model): the body's `pin = expr` drives the shared
  net and reads of `pin` read the resolved value, so parallel pads fold through
  `impl Resolve for Logic` — a driven '0'/'1' beats 'Z', contention is 'X'.
- **Symbolic enum/`Logic` printing** — `print!("{}", sig)` shows a variant symbol
  (`'X'`, `Idle`) instead of the raw discriminant, on the interpreter, JIT, and
  native binary. Signals carry their enum type and the design exports a
  discriminant→symbol map (`enum_syms`) spanning std.
- **Generate loops** — `for i in lo..hi { let inst = Sub { .. } }` unrolls to
  one sub-instance per iteration, with the loop index substituted into instance
  names, type arguments, and indexed connections (`.x = wires[i]`,
  `.y = wires[i+1]`, folded to concrete element signals). Unrolled identically
  in the elaborator (hierarchy/`siox tree`) and the IR lowerer (signals and
  connection drivers), so the interpreter, JIT, and native binary all see the
  same instance graph (differential-tested, both loop directions).
- **`await` / `clock` timing primitives** — `await 10ns` (advance time),
  `await clk::rising` (edge; also `::falling`/`::event`), `await cond`
  (condition), and `clock(clk, period)` for a free-running background clock.
  Runs identically on the interpreter, the JIT, and the native test binary.
- **Rust-style operator traits** — operator overloading now uses named traits
  with Rust's `std::ops` names (`impl Add for Complex { fn add(...) }`,
  `BitAnd`/`bitand` for `and`, `Not` for unary `not`); one `impl Ord`
  (`fn cmp -> Ordering`) derives all six comparisons (replaces `impl "<=>"`).
  Mixed operands use the trait's type argument, exactly Rust's spelling:
  `impl Add<integer> for Complex`. Quoted operator-trait names
  (`impl "+" for T`) are removed — a targeted parse error points at the
  Rust-style name. Future custom operators are reserved as
  `impl ops::custom<"sym", Rhs> for T`.
- **Type-targeted attributes** — `pub attr external_clock: Bool for Pll;`
  declares an attribute valid only on that type; applied per instance
  (`#[external_clock = true] let p = Pll { .. };`), validated (E-P006 on the
  wrong target, unknown names reported), and preserved through elaboration
  (shown in `sioxc tree`) for future export to external tools.
- **Explicit conversions: `T(x)` and `resize(x, n)`** — `unsigned[16](a)`
  zero-extends, `signed[16](s)` sign-extends from an signed source, `unsigned[4](a)`
  truncates, `integer(s)` crosses to the kernel; `resize` keeps the family
  and takes its width as a const-evaluable value argument. Typed as their
  target (the E-P003 friction now has its answer); lowered in hardware
  (sign-extension included), masked in testbench evaluation and the native
  binary.
- **Signed division and arithmetic shift-right for `signed`** — now std source
  (`std/bits.siox`), built on `resize` and `self::width`: magnitude divide +
  sign restore; top-bit mask fill. `-20 / 3 = -6`, `-20 >> 1 = -10`, verified
  on interp, JIT, and native.
- **`std::prelude`, auto-loaded** — `Bit`/`Logic`/`Bool`/`Clock`,
  `unsigned`/`signed`, `Boolean`/`Ordering`, `string`, `Time`/`Freq` are in scope in
  every file with no `using` (like VHDL's implicit `std.standard`). Ends the
  silent kernel-fallback: a bare file now gets signed `signed` comparison and
  `10ns` out of the box. A std root without `prelude.siox` skips it silently.
- **Signedness fully erased from the compiler's types** — the vestigial
  `signed` field on `Ty::Vector` / `EType::Vector` is gone (both are now just
  `{ width }`), `vector_families` is a membership set (not name->signed), the
  dead sign-extension path in lowering is removed, and the struct-attribute
  machinery (added only for `#[vector]`/`#[signed]`) is reverted — no struct
  carries attributes. `signed` and `unsigned` are now the *same* compiler type
  (a bit vector of width N), distinguished purely by their operator impls;
  errors show both as `unsigned[N]`. All engines + differential green.
- **No signedness marker at all — it lives in the operator impls** — the
  `Signed` trait is gone too. `signed` is signed purely because its `Ord`/`Shr`/
  `Div` impls are (signed compare, arithmetic shift, signed divide),
  dispatched by type at lowering; `unsigned` uses the kernel's unsigned ops. The
  compiler tracks no signedness. Sign-extension on widening — the one thing
  that isn't an operator — becomes the library `std::bits::sext`:
  `signed[16](sext(x))` for signed widening, bare `signed[16](x)` is a raw resize.
  All engines green.
- **`#[signed]` removed — signedness is the `Signed` capability trait** —
  unlike `#[vector]` (structural, redundant with shape), signedness is a
  *capability* (it changes comparison, shift, division, widening), so it
  belongs as a trait like signed's other signed behaviours, not metadata.
  `impl Signed for signed {}` (std::ops) replaces `#[signed]`; the compiler reads
  it only to sign-extend on widening (compare/shift/div are already signed's own
  impls). A user `struct MyWord : Logic[];` is unsigned; `impl Signed for
  MyWord {}` makes it signed (sign-extends on widen — verified). No struct
  carries a compiler attribute anymore.
- **`#[vector]` removed — bit vectors are recognized by shape** — an array
  of bits *is* a vector, so a bodyless struct deriving from `Logic[]`/`Bit[]`
  (`struct unsigned : Logic[]`) is a packed bit vector with no annotation needed;
  the shape is the definition. Only `#[signed]` remains, for the one thing the
  shape can't say (unsigned and signed are both `Logic[]`). All three engines'
  recognizers (types/elab/ir) switched from reading the attribute to the shape.
- **Boolean operators are boolean-per-bit** — `and`/`or`/`xor`/`not` are one
  family (no bitwise-vs-logical pair): plain boolean on `Bool`, and per-bit
  on bit-derived types, returning the same bit array (VHDL logic-vector
  style, `unsigned[32] and unsigned[32] -> unsigned[32]`). Intrinsic to bit types — no
  per-type impl (the redundant unsigned impls were removed; Logic keeps its
  4-value truth table). Rejected on non-bit types (`real`/`Char`). Fixes the
  earlier logical-vs-bitwise confusion: the engines were logical on
  multi-bit words (`12 and 10` gave 1); now correctly per-bit (8) on all
  three engines.
- **Generic functions, trait bounds, and `where`** — `fn maxi<T: Ord>(a, b)`
  (or the `where T: Ord` spelling, exact sugar). Fns inline, so a call is a
  monomorphization: the body dispatches operators on the caller's concrete
  type, and the bound is enforced at the call site (a named type needs an
  explicit `impl Tr`; kernel scalars/vectors satisfy built-ins). Verified on
  interp/JIT/native (examples/generic_test.siox, where_test.siox). The
  `where`-clause proposal note is now implemented and removed.
- **Built-in unsigned/signed fully removed** — the compiler no longer has `UInt(w)`
  / `Int(w)` types or any `unsigned`/`signed` name-check. Its only numeric-vector
  notion is a generic `Ty::Vector { width, signed }` / `EType::Vector` — a
  packed bit vector, the irreducible hardware fact. All recognition
  (array-vs-vector, conversion syntax, port width, signedness) flows through
  the `#[vector]` family set. `unsigned`/`signed` are purely std names; the strings
  survive in the compiler only as conventional display/trait-key output for
  an unsigned/signed vector. Suite (default + interp) + corpus green on all
  three engines.
- **Representation attributes `#[vector]` / `#[signed]`** — the numeric-vector
  layout is now *declared by std*, not inferred by the compiler from the
  `: Logic[]` shape. `std/bits.siox` marks `#[vector] struct unsigned` and
  `#[vector] #[signed] struct signed`; the compiler recognizes families by the
  attribute and drops the last name-recognition residuals (`is_int_type` is
  now `integer`-only). Attributes attach to struct declarations, validated
  against a `struct` target. Replaces the short-lived `Signed` marker trait.
- **unsigned/signed dropped as compiler-magic names** — they are now ordinary
  `struct unsigned : Logic[]` / `struct signed : Logic[]` declarations in
  `std/bits.siox`, no longer seeded builtins. The compiler recognizes any
  array-derived Logic family (`struct F : Logic[]`) as a numeric vector and
  reads `impl Signed` (std::ops) for the interpretation — so a user
  `struct Word : Logic[]` behaves exactly like unsigned, and fixed-point families
  follow the same path. Resolve seed + the `path_ty` name-mapping removed;
  the efficient `UInt(w)/Int(w)` encoding is now derived from the
  declaration. Whole suite (126 tests, incl. the JIT-vs-interp differential
  harness) + corpus green across all three engines.
- **`Clock : Bit` + inherited enum-variant paths** — `Clock` now derives
  from `Bit` (was a duplicate declaration), so `Clock(b)`/`Bit(clk)` convert
  for free. `Child::InheritedVariant` paths (`Extended::A` from a base enum)
  now resolve. Tests across syntax/types/ir plus an end-to-end derivation
  showcase (examples/derive_chain_test.siox).
- **Nominal type derivation** — `enum B : A` / `struct B : A` (with
  optional `{ … }` to extend) create distinct types reusing a base's
  representation. std's logic scalars became the chain `Bit → ULogic : Bit →
  Logic : ULogic`, retiring `std/logic/unresolved.siox` — the
  resolved/unresolved split is now a real derivation (Logic gains `Resolve`,
  ULogic doesn't). Total conversions are auto-synthesized for `T(x)`
  (parent-struct projection, enum variant-subset — representation-identity),
  so the explicit crossing impls are gone; non-total directions still need
  `impl From`. Never implicit, no `as`. Array-base-with-fields and duplicate
  inherited members are errors. All engines.
- **`warn!` + the no-exceptions decision** — siox has no `throw`/`catch`
  (incompatible with synthesizable hardware and pure inlined functions);
  errors are signals, panics, or probe-and-branch. `warn!(cond, "msg")` is
  the non-fatal sibling of `assert!`: reports to stderr and counts in the
  test summary (`ok ... 1 passed; 0 failed; 2 warnings`) without failing.
  All three engines.
- **`std::fs` primitives** — typed file IO: `read<T>(path)` constructs binary
  values or decodes a string, and `exists(path)` probes. No handles, no modes, no `with`
  — nothing to close. In initializer position the *compiler* reads the file
  (include_bytes! style): contents bake into `Signal.init`, so the native
  binary carries its ROM with zero runtime IO (verified: binary passes after
  the source file is deleted). Format loaders (hex images, CSV) are parsing
  libraries, deliberately NOT std.
- **S5 `std::rand` + S7 text encodings** — `rand()`/`randint(lo, hi)`/
  `uniform()`/`seed(n)` as ordinary runtime functions: one deterministic
  xorshift64* shared by the runner and the native harness, so every engine
  reproduces the same sequence from the same seed. `std::text`
  gains the encoding tables (`unicode`/`ascii`/`char_of`) over the new
  `Char(n)` conversion; character literals write natively as code points.
- **S3: `print!`, `stop()`, `finish()`** — the bang marks a *macro*
  (compile-time expansion / source capture: `print!`, `assert!`); everything
  else is an ordinary function — the language does not classify functions by
  purity. `print!` format-expands at compile time (`{}` renders per argument
  kind, reals as floats); `stop()`/`finish()` end a test cleanly with the
  time. Native lowering compiles `print!` through the fixed runtime ABI. `clock()`
  removed — the `after`-form is the one generator.
- **Dynamic range asserts + real initial values** — a ranged numeric
  (`integer<1..10>`) is checked after every settle in the native runtime;
  leaving the domain fails the simulation with the signal, value, and time
  (`n = 11 left its range 1..10 at 95000000 fs`). Enabler: `let v: T = 1;`
  initial values now actually apply during the fixed runtime reset instead of
  everything starting at zero.
- **Conversion fit checking** — a constant conversion argument must be
  representable in the target: `unsigned[4](300)` / `signed[4](-9)` are
  compile-time errors (signed domains respected; simple const expressions
  fold). Dynamic range checks deferred to the simulation-reporting design.
- **The `From` conversion trait** — `T(x)` on a named type dispatches to
  `impl From<Source> for T` (struct-valued results included): `Complex(10)`,
  and the `Logic(u)`/`ULogic(l)` resolved/unresolved crossing, all std
  source. Char literals now type into user enums with matching character
  variants. Nothing converts implicitly (spec 3.17 unchanged).
- **`extern "C"` blocks** — foreign C functions callable from siox
  (`real` = double, integer types = 64-bit words), in hardware and
  testbenches; std::math is now literally an extern block over libm, and any
  C symbol works (`labs` from libc verified in hardware on JIT + native).
- **Module-level functions** — `fn` is an item: inlined in hardware,
  const-evaluated in width positions (`unsigned[clog2(DEPTH)]`), callable in
  testbenches. std gains `abs`/`min`/`max`, `clog2`.
- **`std::math` real functions** — `sqrt`/`sin`/`cos`/`exp`/`log`/`pow`/
  `floor`/`ceil`/`round` as kernel externs (libm / LLVM intrinsics), plus
  `PI`/`E` real constants.
- **Parallel-driver resolution (`Resolve`)** — a signal driven from several
  contexts (impl blocks / connections) folds through its type's
  `impl Resolve` (`Logic` gets the std_logic table: tristate buses work,
  contention is 'X'); types without one error — the VHDL unresolved-type
  safety rule. `std::logic::unresolved::ULogic` is the checked mirror.
- **unsigned/signed operators moved to std** — only the kernel types (`integer`,
  `real`) keep built-in operators; `unsigned[N]`/`signed[N]` arithmetic and shifts
  are now `impl Add for unsigned` etc. in `std/bits.siox`, and `signed` gains
  **signed comparison** via a sign-aware `impl Ord for signed` (library source,
  not compiler code; `self::width` is available inside operator impls).
  Overload selection tightened: exact rhs match, then integer-literal
  coercion — a sole candidate is never taken on a known mismatch.
- **Python-style array iteration + testbench locals** — `for x in xs`
  iterates any array (`for i in 0..n` now binds `i` too); `xs::len` joins the
  `::` metadata attributes; testbench `let`s run in statement order and
  unconnected names are real locals. All three paths (interp, JIT, native
  binary — arrays via generated id tables).
- **Rust-style `if` expressions** — `y = if sel { a } else { b };` with
  required `else` and `else if` chains; lowers to a select everywhere
  (hardware drivers, operator-impl bodies via the inliner, testbench
  evaluation, and the native binary as a C conditional). There is still no
  `?:` — the spec freezes if/else as the only conditional form.
- **VHDL-style delayed assignment** — `clk = not clk after 5ns;` is the
  canonical clock generator (self-toggle registers on the event wheel), and
  `rst = '0' after 12ns;` is a one-shot delayed write (value evaluated at
  schedule time). `after` is positional, not a reserved word; testbench-only
  (hardware rejects it); works on interp, JIT, and the native binary (clock
  idiom; one-shots error cleanly there for now).
- **Hierarchical simulation** — an entity may instantiate sub-entities; each
  instance lowers into its own signal namespace (`Add2.s1.a`) and every port
  connection becomes a driver. Multiple instances of one entity take
  per-instance parameters (`Reg<8>` and `Reg<4>` in one parent size correctly).
- **Bare-file compile / `sioxc <file>`** — compiles the `#[top]` design to a
  native object (rustc-shaped); `--top` picks the top entity.
- **`sioxc test --no-run`** — links a standalone native test binary that runs
  every `#[test]` with libtest-style output and a name filter.
- **Compiled backend** (`siox-llvm`, inkwell): a **JIT** (`sioxc test`) and
  **AOT** native objects, both driving the shared test runner via an `Engine`
  trait.
- **Differential harness** — the JIT is verified bit-for-bit against the
  interpreter oracle across the expression surface (`--features interp`).
- Examples: `hierarchy_test`, `multiclock_test`, `instances_test` (two
  instances of one entity on different clocks), `await_test`, `top_counter`.

### Changed
- **Loop ranges are now inclusive and directional.** A numeric `for i in
  lo..hi` range includes both ends and follows its written direction (`0..2` →
  `0,1,2`; `2..0` → `2,1,0`), matching bit slices, array types, and `range`
  constants — `..` now means the same thing everywhere (it is *not* Python's
  half-open `range`). Loops were previously half-open and ascending-only; an
  index loop over an `N`-element array now runs `0..N-1`. Applied uniformly in
  the elaborator, the IR lowerer, the testbench interpreter, and the C/native
  emitter.
- **LLVM is the default execution engine.** `sioxc test` JIT-runs and
  `sioxc sim --wave` JIT-traces; the default build needs an LLVM toolchain
  (`--no-default-features` for an LLVM-free build).
- **Interpreter feature-gated off** (`interp`, off by default). It stays in-tree
  as the differential oracle and the >64-bit fallback; the engine-generic test
  runner (`Testbench`, `await`/`clock`, `assert!`) is always compiled and the
  JIT drives it.
- **Simulation time moved to the runner/kernel.** The `Engine` trait is now
  purely combinational (`set`/`read`/`settle`); the runner owns `time_fs` and
  the event wheel — deliberately the factoring digital events, Phase-2 analogue
  timesteps, and cocotb will all share.
- **Split the simulation kernel from the interpreter.** The test runner —
  `Engine` trait, `#[test]` discovery, stimulus, `await`/`clock` scheduler,
  time, waveform recording — moved to a new **`siox-run`** crate (engine-agnostic,
  always compiled). `siox-sim` is now *only* the delta-cycle interpreter (one
  `Engine`), pulled in via `--features interp` as the differential oracle — the
  rustc/Miri split at the crate level.
- **Compiler renamed `siox` → `sioxc`** (crate + binary) — the rustc side of the
  planned rustc/cargo split (the cargo-like `pcb`/`circuit` is a future repo).
- `test` reports in **libtest style** (`running N tests` … `test result: …`).

- **Tops-only lowering.** Only `#[top]`/`#[test]` roots lower; sub-entities and
  a testbench's DUTs lower recursively per-instance (`CounterTest.dut.*`), so
  two instances of one entity in a testbench no longer share state.
- **The native test binary got a real event wheel** — the fixed Process runtime
  tracks simulation time and per-clock next-edge state, so multiple clocks of
  different periods interleave correctly (previously all clocks toggled in
  lockstep) and `await <duration>` advances real time.

- **`wait` and `tick()` removed — `await` is the one timing primitive.**
  `wait` is a parse error (recovering as `await`); `tick()` fails with a
  pointer to the replacements: a manual pulse is plain code
  (`clk = '1'; await 5ns; clk = '0';`) and edge-driven tests use a generator
  (`clk = not clk after 5ns;`) with `await clk::rising`. `tick()` returns
  later as a std function. All examples converted.

### Fixed
- **JIT-traced VCD timestamps** were frozen at `#0` (the JIT engine reported
  time 0). The runner now owns time, so waveforms carry real timestamps and
  multiple clocks interleave correctly on one event wheel.
- **Hierarchical designs** with submodules wired up wrong (lowering was flat,
  per entity type); now per-instance with connection drivers.
- Divide-by-zero yields `0` consistently in hardware and test expressions; the IR validator
  rejects malformed IR before codegen.

### Deferred / by design
- **Signedness is not compiler-hardcoded.** `signed[N]`/`unsigned[N]` operators — and
  signed compare/divide/arithmetic-shift — will live in `std` as operator-trait
  impls, deleting the last numeric shim (#37). The compiler already inlines such
  impls (`Complex` in `std/math.siox` is the proof).
- **cocotb** integration (VPI/GPI) is a later, separate layer (#36).
