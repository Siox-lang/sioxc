#!/usr/bin/env python3
"""Instances connected to the elements of arrays: two compilers compared.

    scripts/bench/many_ports.py OLD NEW [--sizes 8,34,200] [--types Bit,Logic]
        [--shapes one,all] [--runs 5] [--ms 300] [--build]

OLD and NEW are `sioxc` binaries, each with its `std` beside it or given by
--std. Every test clocks N registers, each between an element of `d` and the
same one of `q`. The shapes:

    one          one element is written in each cycle
    all          every element is
    idle         none is: the clock alone runs
    entity-one   the registers are in an entity with the arrays as its ports
    entity-all
    signals      no instances: as many signals of the test, one of which changes

Prints the processor time of a cycle with each, and by how much NEW is slower
(the median of --runs, one of the one and one of the other in turn); with
--build the time of the build. Fails where NEW is more than --limit per cent
slower, or where the two print different results. Where the two binaries are the
same there is nothing to measure: identical ones differed by 17% on a machine
with other work. What is slower is measured once more, with three times the runs.
"""

import argparse
import filecmp
import os
import resource
import statistics
import subprocess
import sys
import tempfile

VALUES = {
    "Bit": "if {} % 2 == 0 {{ '1' }} else {{ '0' }}",
    "Logic": "if {} % 2 == 0 {{ '1' }} else {{ 'Z' }}",
    "Bool": "{} % 2 == 0",
    "Mode": "if {} % 2 == 0 {{ Mode::Run }} else {{ Mode::Stop }}",
}
SHAPES = ["one", "all", "idle", "entity-one", "entity-all", "signals"]


def program(ty, size, shape, cycles):
    def value(of):
        if ty in VALUES:
            return VALUES[ty].format(f"({of})")
        return f"{ty}(({of}) % 2)"

    if shape == "signals":
        signals = "".join(
            f"  let a{i}: {ty} = {value(str(i))}; let b{i}: {ty}; b{i} = a{i};\n"
            for i in range(size)
        )
        return f"""module m;
use std::logic::*;
use std::bits::*;
enum Mode {{ Idle, Run, Stop }}
#[test] entity T {{}}
impl T {{
{signals}  process {{
    for r in 0..{cycles - 1} {{ a{size - 1} = {value('r')}; await 1ns; }}
    print!("{{:?}} {{:?}}", b0, b{size - 1});
  }}
}}
"""
    array = f"[{ty}; {size}]"
    registers = (
        f"for i in 0..{size - 1} {{ let u: Reg = {{ .clk = clk, .d = d[i], .q = q[i] }}; }}"
    )
    top = ""
    if shape.startswith("entity"):
        top = (
            f"entity Top {{ clk: Bit in, d: {array} in, q: {array} out }}\n"
            f"impl Top {{ {registers} }}\n"
        )
        registers = "let top: Top = { .clk = clk, .d = d, .q = q };"
    write = {
        "one": f"d[r % {size}] = {value(f'r / {size} + r')};",
        "all": f"for i in 0..{size - 1} {{ d[i] = {value('i + r')}; }}",
        "idle": "",
    }[shape.removeprefix("entity-")]
    return f"""module m;
use std::logic::*;
use std::bits::*;
enum Mode {{ Idle, Run, Stop }}
entity Reg {{ clk: Bit in, d: {ty} in, q: {ty} out }}
impl Reg {{ let r: {ty}; process {{ if clk.rising() {{ r = d; }} }} q = r; }}
{top}#[test] entity T {{}}
impl T {{
  let clk: Bit = '0'; let d: {array}; let q: {array};
  {registers}
  process {{
    for r in 0..{cycles - 1} {{ {write} await 1ns; clk = '1'; await 1ns; clk = '0'; }}
    await 1ns;
    for i in 0..{size - 1} {{ print!("{{:?}}", q[i]); }}
  }}
}}
"""


def timed(command):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    result = subprocess.run(command, capture_output=True)
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    if result.returncode:
        sys.exit(f"{command[0]} failed:\n{(result.stdout + result.stderr).decode()}")
    return after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime, result.stdout


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("compilers", nargs=2, metavar=("OLD", "NEW"))
    parser.add_argument("--std")
    parser.add_argument("--sizes", default="8,34,64,200,1000")
    parser.add_argument("--types", default="Bit,Logic,Bool,Mode,unsigned<1>,unsigned<8>")
    parser.add_argument("--shapes", default=",".join(SHAPES))
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--ms", type=int, default=300, help="processor time of a run")
    parser.add_argument("--limit", type=float, default=3.0)
    parser.add_argument("--build", action="store_true")
    options = parser.parse_args()
    slower = []
    with tempfile.TemporaryDirectory(dir=os.environ.get("BENCH_DIR")) as directory:
        source = os.path.join(directory, "bench.siox")
        binaries = [os.path.join(directory, name) for name in ("old", "new")]

        def build(text):
            with open(source, "w") as file:
                file.write(text)
            times = []
            for compiler, binary in zip(options.compilers, binaries):
                std = options.std or os.path.join(os.path.dirname(compiler), "std")
                # The name is in the binary.
                made = os.path.join(directory, "test")
                command = [compiler, "--std", std, "--test", source, "-o", made]
                times.append(timed(command)[0])
                os.replace(made, binary)
            return times

        for shape in options.shapes.split(","):
            for ty in options.types.split(","):
                for size in map(int, options.sizes.split(",")):
                    build(program(ty, size, shape, 1000))
                    probe = max(timed([binaries[0]])[0], 0.001)
                    cycles = max(1000, int(1000 * options.ms / 1000 / probe))
                    built = build(program(ty, size, shape, cycles))
                    name = f"{shape:11} {ty:12} {size:5}"
                    if filecmp.cmp(*binaries, shallow=False):
                        print(f"{name}   the same binary", flush=True)
                        continue
                    printed = set()
                    for runs in (options.runs, 3 * options.runs):
                        times = [[], []]
                        for _ in range(runs):
                            for binary, of in zip(binaries, times):
                                time, text = timed([binary])
                                of.append(time)
                                printed.add(text)
                        old, new = (statistics.median(of) for of in times)
                        more = 100 * (new / old - 1)
                        if more <= options.limit:
                            break
                    line = f"{name} {old / cycles * 1e9:9.0f} {new / cycles * 1e9:9.0f} ns {more:+6.1f}%"
                    if options.build:
                        line += f"   build {built[0]:.2f} {built[1]:.2f} s"
                    if len(printed) > 1:
                        line += "   DIFFERENT RESULTS"
                    print(line, flush=True)
                    if more > options.limit or len(printed) > 1:
                        slower.append(line)
    print(f"{len(slower)} over {options.limit}%")
    for line in slower:
        print(line)
    return bool(slower)


if __name__ == "__main__":
    sys.exit(main())
