# Packed storage

Status: **in progress** (owner, 2026-12-17). Steps 1 to 5 are implemented. They
go by what std and the source declare of an enum; no logic value is named in the
compiler.

A value takes the smallest field of 1, 2, 4, 8, ... bits that holds what it
can be, the elements of an array sit side by side in whole 8-, 16-, 32- and
64-bit registers, and a stored code is turned into an enum value only where
something reads it out.

| Type | Field | 8 elements | 64 elements |
| --- | --- | --- | --- |
| `Bool`, `Bit` | 1 bit | one 8-bit | one 64-bit |
| enum of 3 or 4 values | 2 bits | one 16-bit | two 64-bit |
| `Logic`, enum of 5 to 16 values | 4 bits | one 32-bit | four 64-bit |
| enum of 17 to 256 values | 8 bits | one 64-bit | eight 64-bit |

Fields are powers of two, so none straddles two registers. A vector that only
ever holds `'0'` and `'1'` needs one bit an element, and keeps it.

## Codes

A signal, a variable and an array hold which variant of its enum a value is, as
an index: the code. Copies, `==` and `match` need no more. The number the source
declares for a variant (`enum A { P = 1, Q = -5 }`) is looked up only where the
source asks for it, as `integer(x)`, in one constant table per enum. So the
count of variants sizes a field, never their numbers, and those can be negative
or have gaps.

This is for enums whose variants are values. One whose variants carry data is a
struct of a tag and the data, and only its tag is such an enum.

A variant's code is the compiler's choice and not part of the language. It is
0, 1, 2, ... in the order of the numbers, but for logic enums.

For a logic enum (`impl LogicEncoding`, up to 16 values, some unknown) the
codes come from std's contract and operator tables, never from a symbol:

- the two binary values are 0 and 1, so a clean vector is its bits spread out;
- the field's top bit is set on the unknown values and no others, so one mask
  finds them;
- the low bit is the value of a known code, and of an unknown one which of the
  two kinds std's operators tell apart it is;
- the bits between tell apart what is left.

As std declares `Logic` today, that happens to give `'0'` 0, `'1'` 1, `'L'` 2,
`'H'` 3, `'X'` 8, `'U'` 9, `'Z'` 10, `'W'` 12, `'-'` 14. Another declaration, or
another type, gets its own.

`src/ir/storage.rs` is the one place that decides both. `Design::enum_numbers`
holds the way back, for explicit conversions and for `sx_set`/`sx_read`, through
which C code exchanges source numbers. `sx_set_word`/`sx_read_word` carry the
stored words.

## Vectors

An array keeps each element's code whole, in a field. A vector (`unsigned<64>`)
is a number as well, so it keeps the same codes with their bits grouped (owner,
2026-12-17): the lowest bit of every element, then the next bit of every
element, up to the top one. Each code is stored once, and the lowest group is
the number.

- `+`, `*`, `<` and a conversion to a number use the lowest group as it is. The
  vector is known if the top group is zero.
- `and`, `or`, `xor`, `not` and whatever is written with them are one truth
  table over the groups (`src/ir/logic_planes.rs`), one word each.
- Copies, slices, shifts and concatenation do the same to every group.
- Reading or writing one element touches every group.

A vector is two signals: its own, which holds the lowest group and so is the
number, and a companion (`$meta`, `companion_width`) with the groups above it
side by side. A vector that never holds an unknown has no companion.
`src/ir/storage.rs` says where each group is (`group_parts`,
`companion_parts`), and the runtime reads how many groups there are from
`sx_companion_groups`.

An operator on a vector takes the tables of its element enum: a vector of a
logic type the source declares itself gets that type's `and`, `or` and `not`.
Std's default logic type (`DEFAULT_LOGIC_TYPE`) is only taken where nothing
names an element, as for a string literal of no type yet.

Measured in C on 64 elements, in instructions, for the value bit and companion
of today, for whole fields, and for groups:

| | Today | Fields | Groups |
| --- | --- | --- | --- |
| `and` | 835 | 143 | 25 |
| `not` | 267 | 44 | 8 |
| `+` | 24 | 50 | 14 |
| `<` | 18 | 36 | 8 |
| `*` | 24 | 703 | 14 |
| to a number | 1 | 219 | 1 |
| read an element | 26 | 20 | 17 |
| write an element | 82 | 71 | 31 |

Under 16 elements, reading or writing a single one costs more than today.

## Readouts

Printing, waveforms, the debugger and explicit conversions map a code to its
symbol or number. Comparing with a named value does not: the name becomes its
code when the design is compiled.

How an array is stored does not show: a waveform has a variable for each of its
elements and the debugger an array of them, with the names of their variants. A
vector (`unsigned<8>`) is one variable of digits.

## Elements of one signal

Elements that share a signal still behave as signals of their own. What each
write says about the bits it covers (`Driver::part`, `NextUpdate::part`) makes
that possible:

- **Writers.** Two processes, instances or statements that write different
  elements do not conflict. `element_writers.rs` joins them into one driver and
  one event block. Only an element that two of them write is an error, and the
  message names it: `E.y[3]`. An index known only at run time covers them all.
- **Order.** `c[i]` may depend on `c[i - 1]`. Elements that feed one another
  get a signal of their own for the calculation (`element_order.rs`), so a
  carry chain settles in one pass and is not reported as a loop.
- **Holding.** An element no path writes keeps its value, unless drivers of its
  type resolve: a vector of `Logic` lets go of it (`'Z'`), as it always has.
- **Events.** `y[3]::event` is an event of the signal in which that element
  changed, and `y[3]::old` is that element of the old value.

One difference is left. A continuous `o = y[3]::old;` with no `::event` in it
is worked out again when any element changes, and by then the old value is the
present one. It has no settled meaning for a scalar either: after `c` changes,
`o = c::old` keeps the value before and `p = c::old xor d` uses the one after.

## Arrays

An array of enums, `[Bit; 8]` or `[State; 3]`, is stored as a vector is, with a
field per element: its left element is the highest. `LayoutKind::Packed` with no family
stands for it, and `SourceLayout::array` decides it, for both engines. The field
of an element is its variant's code, so an element of `[Logic; 8]` holds its
whole code in its field, where a vector groups the same bits across its
elements. Constants keep an entry per element, since
sizes and other constants read them one at a time; `bind_value_layout` joins
them where they meet storage.

Slices keep the order they are written in, also against the declared direction:
`y[7..4] = a[0..3]` puts `a[0]` in `y[7]`. Part of an array is an array from
zero, whatever labels it was cut from.

Connecting or assigning an array of another range goes by position, the left
element to the left one (`docs/proposals/conversions.md`). A port and a constant
used to match labels where the elements were signals of their own; arrays of
vectors and structs go by position too since step 6.

An operator on an array of a logic enum takes its enum's table, as one on a
vector does, and applies it to every element at once: the bits of the codes
in the fields are planes interleaved at the field's stride, and each bit of a
result's code is one sum of products over them
(`logic_planes::interleaved_codes`); `(not a) and b` is one table. An array of
vectors in fields does the same with its planes a group apart. `xnor` of three
`Logic` took 110 machine instructions and of sixteen 612, inlining std's
scalar operator per element; it takes about 30 for either. An operator whose
enum has no table for it goes element by element through its impl.

### Arrays of vectors and structs (step 6)

An array of vectors or structs is one packed signal too: `LayoutKind::Packed`
with no family and no `element_enum`, and with `element`, the layout of one
element. Each element sits in a field of `field` bits, the smallest power of two
that holds it up to `WIDEST_PACKED_FIELD`, whole 64-bit words above that, so a
field never straddles a register.

What an element holds is its stored form (`storage::stored_leaves`), which
`SourceLayout::array` reads off the element:

- a vector of N elements of an enum with more values than its two binary ones
  holds its codes grouped, lowest group first: the value plane, then the
  companion (`companion_width(N)`). That is the vector's signal followed by its
  companion, `4N` bits: `[unsigned<8>; 4]` has four 32-bit fields, 128 bits;
- a vector of an enum of only the two binary values holds its value plane,
  N bits: `[W<8>; 4]` of `Bit` has four 8-bit fields;
- an enum its code, a number its bits, an array that is a packed signal its
  bits;
- a struct its fields' stored forms side by side, the first declared lowest, as
  a struct value is laid out, with nothing between them.

A part of an element no field of which can be stored so (a handle, a payload
enum, an array of separate signals) keeps the array a signal per element. So
does a struct with a view or a direction on a field (`down: [Bus; N]
Requester`): each field of each element has its own direction, so its own
signal. So does the record of a labelled generate scope (`Entity#label`):
its fields are the scope's signals, each its own.
Whether a vector holds codes depends on its type, not on what is written to it:
the container is chosen by what the element can hold.

A leaf is a vector or scalar inside an element: `mem[2]`, `ps[1].x`. Reading
one as a value gives what a signal of its own gives: the value plane is its
value, and the bits from there on are its codes, as a companion's are. Writing
one puts the written value's codes there. Since hardware lowering only knows a
value's companion once metavalues have been propagated, it writes the value
plane and records the write (`LeafWrite`); propagation then puts the codes of
that value in the leaf, in each driver and update of the array. An index known
at run time reads or writes one field.

The array has no companion of its own, as an array of enums has none. The
elements of one signal still behave as signals of their own, through the bits
each write covers (`Driver::part`): a write of a leaf covers its bits, of an
element its field.

The testbench engine keeps a variable of such an array in the same stored form
as the signal, so binding one to the other copies the bits. The runtime reads a
leaf's codes from the same signal: `sx_wave_signal_companions` names the signal
itself and `sx_wave_signal_companion_fields` the bit its companion starts at.
Waveforms and the debugger show each element as a separate signal did: a
vector of digits, or a struct by its fields, an array in a field by its
elements. The debugger's `name$logic` view of such an array, or of a struct
with one in a field, reads each element's codes out of its field; no companion
is needed. Both follow an array in a field of an element into its elements'
fields for their codes, as `storage::companion_spans` does.

Contested elements resolve one by one: where drivers of the array write the
same element, each of its leaves resolves through its enum's `Resolve`, as
separate signals' drivers do; an element one driver writes is that driver's.
A vector's drivers, and a vector leaf's, resolve through `Resolve`'s table
over the groups of their codes, every digit at once, one driver after
another; an enum with no table resolves digit by digit through its impl. Two
drivers of `Word<4>` took 539 machine instructions digit by digit, through a
lookup indexed by both codes, and take 99.

A field of a struct element is a place as an element is: `ps[i].x = d`
writes the leaf's bits in element `i`'s field, at a run-time index too, and
`ps[i].inner.n` the bits of a nested struct's field. A procedure whose `self`
is such an element (`rows[k].set(v)`) writes its leaves the same way, and a
struct literal initializes an element leaf by leaf. A leaf that keeps no codes
(a `Char`, an `integer`) has no companion: reading one gives its bits and
nothing more, whatever the element's other leaves hold. A testbench storage of
such an array bound to separate signals (an array port with a view) copies
each leaf's value plane to its signal and its codes to the signal's companion
(`stored_binding_leaf`). A local array of structs in a function, and a
constant table of them, are kept in fields the same way: a write of an
element or of one of its fields replaces those bits of the local, and a table
is seeded leaf by leaf from its folded constants, each vector's codes
with its value plane.

A delayed write (`ps[i].x[k] = d after t`) schedules what it writes as a value
of its type has it, the codes of its vectors in the event's companion, so a
digit and its codes stay one scalar: the event's lanes are the written
scalars, and its offset is where the element starts in its root plus where
the written bits are in the element's value. An element's value takes no more
bits than its field, so no two scalars of a root share an offset, and a write
of a whole field and a later write of one of its digits meet on that digit's
waveform as writes of separate signals would. When the event expires, what it
still drives goes back into the field (`write_scheduled_composite`).

A file holds an element's value bits, not its field: `read<T>` of an array of
vectors and `read<Vec<T>>` of such elements take the elements' bits side by
side, first lowest, and the runtime puts each where its field is
(`storage::file_segments`, `sx_runtime_read_array_fields`). A runtime array
made of a fixed one takes the elements' values the same way.

A loop that does the same to every element, `y[k] = not a[k]`, becomes one
operation on whole words (`src/ir/element_loops.rs`), in builds without debug
information.

## Steps

1. **One storage module** for field sizes and codes. *Done.*
2. **Codes for logic enums** in the present layout, a value bit and a 4-bit
   companion per element. *Done.*
3. **Arrays of `Bool`, `Bit` and enums in fields**, with dynamic indexes that
   touch one register. Each element was a signal of its own, one byte each.
   - Elements of one packed signal do what separate signals do. *Done.*
   - Arrays of one-bit elements take that storage. *Done.*
   - Arrays of enums with fields of 2, 4, 8 bits and more
     (`WIDEST_PACKED_FIELD`). *Done.*
4. **One code per element of a vector**, its bits grouped, in place of the value
   plane and its companion. Both engines and the runtime share this memory and
   changed together. Hardware operators on a vector took the tables of std's
   default logic type (`DEFAULT_LOGIC_TYPE`), whatever the element was; they
   take the element's own now. *Done.* The 4-bit companion and the switches
   between the layouts (`GROUPED`, `PACKED_VECTORS`, `PACKED_STRUCTS`) are
   gone.
5. **Wide vectors as LLVM vectors** of 64-bit words, which use the SIMD
   registers every target has. A whole-value `and`, `not` or copy of an `i1024`
   already became SIMD in LLVM, and stays as it was. An element at a run-time
   position now reads and changes only the word or two that hold it
   (`src/llvm/process/words.rs`), and a wide signal's words are lanes LLVM
   loads and stores one at a time. For 1,024 elements, grouped, in machine
   instructions: reading `a[i]` went from 123 to 28, writing `y[i]` from 438
   to 147, and a clocked write from 787 to 245. *Done.*
6. **Arrays of vectors and structs** by the same rule: an `unsigned<8>` element
   with metavalues is a 32-bit field. Designed above.
   - Arrays of vectors in fields, in both engines, the runtime, waves and the
     debugger (`tests/packed_composites.rs`). *Done.*
   - Arrays of structs in fields: field places after an index, nested
     structs, initializers, procedures on an element, function locals and
     constant tables, testbench bindings, delayed writes, waves by field.
     *Done.*

Each step keeps the corpus green in both configurations, the IEEE 1164 tables
in `tests/wide_logic_planes.rs`, and the instruction limits in
`tests/value_emission.rs`.
