# Packed storage

Status: **in progress** (owner, 2026-12-17). Steps 1 and 2 are implemented.
They cover any enum with an `impl LogicEncoding`; no type is named in the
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

The code stored for a variant is the compiler's choice and is not part of the
language. `integer(State::Done)` still gives the number the source declares.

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
another type, gets its own. Other enums keep their source numbers as codes.

`src/ir/storage.rs` is the one place that decides both. `Design::enum_numbers`
holds the way back, for explicit conversions and for `sx_set`/`sx_read`, through
which C code exchanges source numbers. `sx_set_word`/`sx_read_word` carry the
stored words.

## Operations on fields

- Copies, slices, shifts, concatenation and indexing move fields.
- `and`, `or`, `xor`, `not` and whatever is written with them are one truth
  table over fields (`src/ir/logic_planes.rs`).
- `+`, `-`, `==` and `<` work on the fields as they are: with the gaps of one
  operand filled, a carry passes through them.
- `*`, `/` and a conversion to a number gather the value bits, compute, and
  spread the result.

## Readouts

Printing, waveforms, the debugger and explicit conversions map a code to its
symbol or number. Comparing with a named value does not: the name becomes its
code when the design is compiled.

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

## Steps

1. **One storage module** for field sizes and codes. *Done.*
2. **Codes for logic enums** in the present layout, a value bit and a 4-bit
   companion per element. *Done.*
3. **Arrays of `Bool`, `Bit` and enums in fields.** Each element is a signal of
   its own now, one byte each. Two parts:
   - Elements of one packed signal do what separate signals do. *Done*, see
     below.
   - Arrays take that storage, with dynamic indexes that touch one register.
4. **One field per logic element** in place of the value plane and its
   companion. Both engines and the runtime share this memory and change
   together. It has to settle two things the companion gets wrong now:
   - In a clocked block, `y = a; y[0] = 'Z';` loses `a`'s unknowns in the other
     elements, because the companion is put together before `a` has one.
   - Hardware operators on a packed vector use the tables of std's default
     logic type (`DEFAULT_LOGIC_TYPE`), whatever the element is. No vector of
     another type reaches them today.
5. **Wide vectors as LLVM vectors** of 64-bit words, which use the SIMD
   registers every target has.
6. **Arrays of vectors and structs** by the same rule: an `unsigned<8>` element
   with metavalues is a 32-bit field.

Each step keeps the corpus green in both configurations, the IEEE 1164 tables
in `tests/wide_logic_planes.rs`, and the instruction limits in
`tests/value_emission.rs`.
