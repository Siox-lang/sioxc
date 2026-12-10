# Remaining standard-library build-out

Status: active proposal; implemented exports live in [std.md](https://github.com/Siox-lang/siox-paper/blob/main/docs/std.md).
Outstanding items are tracked on [the project board](https://github.com/orgs/Siox-lang/projects/1) (Area: std).

## Boundary

Std is the mandatory, vendor-independent library of source-defined types,
operators, conversions, math, text, time and small technology-independent
helpers. Compiler mechanisms and primitive hooks live in the compiler/core;
the current split is documented in [std.md](https://github.com/Siox-lang/siox-paper/blob/main/docs/std.md), not proposed here.

Synchronizers, base metadata, fixed-point formats and initial floating-point
operators are implemented. Floating-point operators execute through the same
canonical Process pipeline in hardware and test processes; the old hardware
tree-inlining limitation is gone. Their syntax and behavior belong in the
reference, not in a completed migration plan.

## Remaining numeric capabilities

1. **Fixed point.** Done: division, the nearest/saturating resizing
   constructor and `resize` with explicit wrap/truncate styles (std.md). Keep
   `ufixed<W, F>`/`sfixed<W, F>` semantics source-owned.
2. **Floating point.** Done: division, square root, conversions to and
   from fixed point, IEEE subnormals (owner, 2026-12-03: always, no flush
   to zero) and `Rounding`'s `Ceil`, `Floor` and `NearestAway` beside
   `Nearest` and `Truncate`, with IEEE overflow per mode (std.md).
3. **Linear algebra.** Testbenches done (owner, 2026-12-09: build it):
   `std::linalg`'s `Vector<T, N>` and `Matrix<T, R, C>` with `+`, `-`,
   `scale`, `dot`, `transpose`, `apply` and `*` (std.md). Remaining: the
   hardware lowerer binds no impl generics, so a generic struct's methods
   have no hardware form yet. These stay ordinary array-backed library
   types, not a compiler vector trait or a second array representation.

The target query remains separate work: simulation accepts reachable host
services, while future elaboration must reject runtime-only operations.
Do not advertise synthesis support merely because a helper is source-defined.

## Acceptance

Each added public declaration needs reference documentation and a runnable
program in the sibling `siox-tests` repository. Exercise hardware and procedural
use through the same native backend, including rounding, overflow, exceptional
inputs, format boundaries and default/`bitpack` parity. Add compiler tests only
where the library exposes a language mechanism; do not hardcode type spellings
or numeric truth tables in the compiler.

## Exclusions

Memories, FIFOs, streams, bus protocols, scoreboards and vendor primitives belong
to IP/project libraries, not std. Vendor-specific metadata belongs to vendor
packages. Foreign HDL package loading and synthesis-facing output remain Phase 3
project/backend work. A verification framework should not grow inside the
compiler as a substitute for the isolated cocotb integration, which is itself
deferred (see [vpi-vhpi](vpi-vhpi.md)).
