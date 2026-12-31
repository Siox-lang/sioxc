#!/usr/bin/env python3
"""Groups of assignments change nothing: random small designs, both ways.

Each design is built with groups and with `--no-groups`; what it prints and its
waveform have to be the same. The designs have logic, registers on plain, gated,
divided and inverted clocks, latches and old values, and tests that change and
read signals between the delta cycles of a moment.

    python3 scripts/test-groups.py COMPILER [--designs N] [--seed N] [FILE...]

With FILE those are compared instead. A design that differs is kept, and named.
"""

import argparse
import os
import pathlib
import random
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

ROOT = pathlib.Path(__file__).resolve().parent.parent


class Design:
    """A random entity `E`, some logic, and a test that drives it."""

    def __init__(self, seed):
        self.random = random.Random(seed)
        self.signals = []
        self.body = []
        self.values = ["d", "x"]
        self.clocks = ["clk", "clk2"]
        self.enables = ["en"]

    def pick(self, *choices):
        return self.random.choice(choices)

    def some(self, names):
        return self.random.choice(names)

    def byte(self):
        return self.random.randint(0, 255)

    def add_clocks(self):
        for number in range(self.random.randint(0, 3)):
            name, clock = f"g{number}", self.some(self.clocks)
            self.signals.append(f"let {name}: Bit;")
            gate = self.pick(f"{clock} and en", f"not {clock}", f"{clock} or not en")
            self.body.append(f"{name} = {gate};")
            self.clocks.append(name)
        if self.random.random() < 0.4:
            self.signals.append("let divided: Bit = '0';")
            self.clocked(self.some(self.clocks), "rising", "divided = not divided;")
            self.clocks.append("divided")

    def add_enables(self):
        for number in range(self.random.randint(0, 4)):
            name, one, other = f"e{number}", self.some(self.enables), self.some(self.enables)
            self.signals.append(f"let {name}: Bit;")
            logic = self.pick(f"not {one}", f"{one} xor {other}", f"{one} and clk2")
            self.body.append(f"{name} = {logic};")
            self.enables.append(name)

    def clocked(self, clock, edge, statement):
        self.body.append(f"process {{ if {clock}.{edge}() {{ {statement} }} }}")

    def add_value(self, name):
        """Logic, a register, a latch, a choice, or a register of an old value."""
        one, other = self.some(self.values), self.some(self.values)
        self.signals.append(f"let {name}: unsigned<8> = {self.byte()};")
        kind = self.random.random()
        if kind < 0.5:
            logic = self.pick(
                f"{one} + {other}",
                f"{one} xor {other}",
                f"{one} - 1",
                f"({one} and {other}) + 3",
                f"{one} + {self.byte()}",
            )
            self.body.append(f"{name} = {logic};")
        elif kind < 0.75:
            edge = self.pick("rising", "rising", "falling")
            more = self.pick("", " + 1", f" xor {other}")
            self.clocked(self.some(self.clocks), edge, f"{name} = {one}{more};")
        elif kind < 0.93:
            enable = self.some(self.enables)
            self.body.append(f"process {{ if {enable} == '1' {{ {name} = {one}; }} }}")
        elif kind < 0.97:
            self.body.append(
                f"process {{ if en == '1' {{ {name} = {one}; }} else {{ {name} = {other}; }} }}"
            )
        else:
            self.clocked(self.some(self.clocks), "rising", f"{name} = {one}::old;")
        self.values.append(name)

    def add_instance(self):
        """An entity with logic of its own, read by a register and by logic."""
        self.signals += [
            "let s: unsigned<8>;",
            "let sr: unsigned<8> = 0;",
            "let sl: unsigned<8>;",
        ]
        one, other = self.some(self.values), self.some(self.values)
        self.body.append(f"let u: Add = {{ .a = {one}, .b = {other}, .y = s }};")
        self.body.append("sl = s xor 85;")
        self.clocked(self.some(self.clocks), "rising", "sr = s;")

    def stimulus(self, show):
        """Changes and looks, some a delta cycle after the one before."""
        between_deltas = self.random.random() < 0.3
        steps = []
        for _ in range(self.random.randint(10, 30)):
            steps.append(
                self.pick(
                    f"d = {self.byte()};",
                    f"x = {self.byte()};",
                    "clk = not clk;",
                    "clk = not clk;",
                    "clk2 = not clk2;",
                    "en = not en;",
                    f"d = {self.byte()}; clk = not clk;",
                    show,
                )
            )
            if between_deltas and self.random.random() < 0.3:
                steps.append("await 0ns;")
            elif self.random.random() < 0.75:
                steps.append("await 1ns;")
        return steps + ["await 1ns;", show]

    def text(self):
        self.add_clocks()
        self.add_enables()
        for number in range(self.random.randint(3, 12)):
            self.add_value(f"v{number}")
        shown = self.random.sample(self.values, 3)
        if self.random.random() < 0.5:
            self.add_instance()
            shown.append(self.pick("s", "sr", "sl"))
        self.random.shuffle(self.body)
        outputs = [f"o{number}" for number in range(len(shown))]
        show = f'print!("{" ".join("{}" for _ in outputs)}", {", ".join(outputs)});'
        test = [f"process {{ {' '.join(self.stimulus(show))} }}"]
        if self.random.random() < 0.2:
            test.append(f'process {{ await o0 == {self.byte()}; print!("hit"); }}')
        if self.random.random() < 0.2:
            test.append('process { await clk2.rising(); print!("edge {}", o1); }')
        lines = [
            "module m;",
            "use std::logic::Bit;",
            "use std::bits::unsigned;",
            "entity Add { a: unsigned<8> in, b: unsigned<8> in, y: unsigned<8> out }",
            "impl Add { let t: unsigned<8>; t = a + b; y = t + 1; }",
            "entity E {",
            "clk: Bit in, clk2: Bit in, en: Bit in, d: unsigned<8> in, x: unsigned<8> in,",
            ", ".join(f"{output}: unsigned<8> out" for output in outputs),
            "}",
            "impl E {",
            *self.signals,
            *self.body,
            *(f"{output} = {value};" for output, value in zip(outputs, shown)),
            "}",
            "#[test] entity T {}",
            "impl T {",
            "let clk: Bit = '0'; let clk2: Bit = '0'; let en: Bit = '1';",
            "let d: unsigned<8> = 1; let x: unsigned<8> = 2;",
            *(f"let {output}: unsigned<8>;" for output in outputs),
            "let e: E = { .clk = clk, .clk2 = clk2, .en = en, .d = d, .x = x,",
            ", ".join(f".{output} = {output}" for output in outputs) + " };",
            *test,
            "}",
        ]
        return "\n".join(lines) + "\n"


def outcome(compiler, source, work, flags):
    """What `source` does when built with `flags`, or None if it does not build."""
    program = work / ("with" + "".join(flags))
    built = subprocess.run(
        [compiler, "--std", ROOT / "std", "--test", *flags, source, "-o", program],
        capture_output=True,
        timeout=300,
    )
    if built.returncode:
        return None
    waves = work / "waves.vcd"
    waves.unlink(missing_ok=True)
    ran = subprocess.run([program, "-o", waves], capture_output=True, timeout=120)
    program.unlink()
    lines = [line for line in ran.stdout.splitlines() if not line.startswith(b"waveform")]
    return ran.returncode, lines, waves.read_bytes() if waves.exists() else None


def differs(compiler, source):
    """What is not the same with groups, if anything is; None if it does not build."""
    with tempfile.TemporaryDirectory() as folder:
        work = pathlib.Path(folder)
        ways = [outcome(compiler, source, work, flags) for flags in ([], ["--no-groups"])]
    if ways[0] is None and ways[1] is None:
        return None
    if ways[0] is None or ways[1] is None:
        return ["build"]
    names = ["exit code", "output", "waveform"]
    return [name for name, one, other in zip(names, *ways) if one != other]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("compiler")
    parser.add_argument("files", nargs="*", type=pathlib.Path)
    parser.add_argument("--designs", type=int, default=200)
    parser.add_argument("--seed", type=int, default=1)
    options = parser.parse_args()
    compiler = os.path.abspath(options.compiler)
    files = options.files
    if not files:
        folder = pathlib.Path(tempfile.mkdtemp(prefix="siox-groups-"))
        for number in range(options.designs):
            files.append(folder / f"design{number}.siox")
            files[-1].write_text(Design(options.seed * 100_000 + number).text())
    with ThreadPoolExecutor(os.cpu_count()) as pool:
        results = list(pool.map(lambda file: differs(compiler, file), files))
    wrong = 0
    for file, result in zip(files, results):
        # A generated design that does not build tests nothing.
        if result or (result is None and not options.files):
            print(f"{file}: {', '.join(result or ['does not build'])}")
            wrong += 1
        elif not options.files:
            file.unlink()
    if not options.files and not wrong:
        folder.rmdir()
    print(f"{len(files)} designs, {results.count(None)} not built, {wrong} differ")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
