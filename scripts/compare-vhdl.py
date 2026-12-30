#!/usr/bin/env python3
"""Compare the waveforms of corpus designs with those of their VHDL twins.

`CORPUS/vhdl/NAME.vhd` is the VHDL twin of `CORPUS/NAME.siox`: the same
entities, instances and signals, driven by the same stimulus. Each `#[test]`
entity has a twin entity of the same name. NVC simulates the VHDL side, and
every signal below the test entity must have the same value at every time.

A VCD file has four values, so 'U', 'W' and '-' compare as 'X', and 'L' and
'H' as '0' and '1'. `tests/mirror` compares all nine.

What NVC gives is kept in `CORPUS/vhdl/NAME.txt`, so that the comparison also
runs where NVC is not installed. Where it is, the record is checked against it;
`--bless` writes the record. A signal NVC leaves out of its waveform is named
in the twin, as `-- NVC does not dump: PATH`.

usage: compare-vhdl.py [--bless] SIOXC STD CORPUS [NAME...]
"""
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

LOGIC = str.maketrans("uUwWxX-lLhHzZ", "xxxxxxx0011zz")


def signal_name(text):
    """The name both languages agree on: VHDL ignores case and has `\\bus\\`."""
    return re.sub(r"\[\d+:\d+\]$", "", text).replace("\\", "").lower()


def enum_name(text):
    """`op_add` is the twin of `Add`, since `and` is a word VHDL keeps."""
    return text.lower().removeprefix("op_")


def read(path):
    """The signals by path below the test, as [(time, value)], and the end."""
    names, widths, changes, scope, time = {}, {}, {}, [], 0
    lines = iter(path.read_text().splitlines())
    for line in lines:
        words = line.split()
        if not words:
            continue
        if words[0] == "$scope":
            scope.append(signal_name(words[2]))
        elif words[0] == "$upscope":
            scope.pop()
        elif words[0] == "$var":
            name = ".".join([*scope, signal_name(" ".join(words[4:-1]).replace(" [", "["))])
            names[name] = words[3]
            widths[words[3]] = int(words[2])
            changes.setdefault(words[3], [])
        elif words[0] == "$enddefinitions":
            break
    for line in lines:
        if not line or line[0] == "$":
            continue
        if line[0] == "#":
            time = int(line[1:])
            continue
        if line[0] in "bB":
            value, code = line[1:].split()
            value = value.translate(LOGIC)
            fill = value[0] if value[0] in "xz" else "0"
            value = value.rjust(widths[code], fill)
        elif line[0] in "sS":
            value, code = line[1:].split()
            value = enum_name(value)
        else:
            value, code = line[0].translate(LOGIC), line[1:]
        history = changes[code]
        if history and history[-1][0] == time:
            history[-1] = (time, value)
        else:
            history.append((time, value))
    return {name: changes[code] for name, code in names.items()}, time


def settled(history):
    """One entry for each time the value really changed."""
    result = []
    for time, value in history:
        if not result or result[-1][1] != value:
            result.append((time, value))
    return result


def waveform(path, entity):
    """The settled signals below the instances of one test."""
    signals, end = read(path)
    entity = entity.lower() + "."
    return {
        name: settled(history)
        for name, history in signals.items()
        if name.startswith(entity) and name.count(".") > 1
    }, end


def record(waveforms):
    """The text of a record: a test, its end, and a line for each signal."""
    lines = []
    for entity, (signals, end) in waveforms.items():
        lines.append(f"test {entity} {end}")
        for name, history in sorted(signals.items()):
            lines.append(" ".join([name, *(f"{time}:{value}" for time, value in history)]))
    return "\n".join(lines) + "\n"


def recorded(text):
    """The waveforms of a record."""
    waveforms = {}
    for line in text.splitlines():
        name, *words = line.split()
        if name == "test":
            signals = {}
            waveforms[words[0]] = signals, int(words[1])
        else:
            pairs = (word.split(":") for word in words)
            signals[name] = [(int(time), value) for time, value in pairs]
    return waveforms


def compare(siox, vhdl, not_dumped=()):
    """The differences between two waveforms."""
    (left, left_end), (right, right_end) = siox, vhdl
    differences = []
    if not left:
        differences.append("Siox has no signals")
    # A Siox waveform ends at its last change, an NVC one where the test ends.
    if left_end > right_end:
        differences.append(f"Siox goes on to {left_end} fs, VHDL ends at {right_end} fs")
    for name, ours in sorted(left.items()):
        theirs = right.get(name)
        if theirs is None:
            if not any(name.startswith(path + ".") or name == path for path in not_dumped):
                differences.append(f"{name}: not in the VHDL twin")
        elif ours != theirs:
            index = next(
                (i for i, pair in enumerate(zip(ours, theirs)) if pair[0] != pair[1]),
                min(len(ours), len(theirs)),
            )
            ours, theirs = (
                "{1} at {0} fs".format(*side[index]) if index < len(side) else "no change"
                for side in (ours, theirs)
            )
            differences.append(f"{name}: Siox {ours}, VHDL {theirs}")
    differences += [f"{name}: not in Siox" for name in sorted(right) if name not in left]
    return differences


def run(command, cwd, limit=60):
    result = subprocess.run(
        [str(word) for word in command], cwd=cwd, capture_output=True, text=True, timeout=limit
    )
    if result.returncode:
        raise RuntimeError(f"{command[0]} failed:\n{result.stdout}{result.stderr}")
    return result.stdout


def simulate_vhdl(source, entities, work):
    """What NVC gives for each test."""
    run(["nvc", "--std=2008", "-a", source], work)
    waveforms = {}
    for entity in entities:
        path = work / f"{entity}.vhdl.vcd"
        run(["nvc", "--std=2008", "-e", entity, "-r", "--stop-time=1ms", "--format=vcd",
             f"--wave={path}", "--dump-arrays"], work)
        waveforms[entity] = waveform(path, entity)
    return waveforms


def check(sioxc, std, corpus, name, work, bless):
    """One design, every test of it. Whether anything differs."""
    source = corpus / "vhdl" / f"{name}.vhd"
    kept = source.with_suffix(".txt")
    program = work / "siox-test"
    run([sioxc, corpus / f"{name}.siox", "--std", std, "--test", "-o", program], work)
    tests = {test.split("::")[-1]: test for test in run([program, "--list"], work).split()}
    problems = []
    if bless or shutil.which("nvc"):
        text = record(simulate_vhdl(source, tests, work))
        if bless:
            kept.write_text(text)
        elif not kept.exists() or kept.read_text() != text:
            problems.append(f"{kept.name} is not what NVC gives now (--bless writes it)")
    if not kept.exists():
        raise RuntimeError(f"{kept.name} is missing (--bless writes it)")
    vhdl = recorded(kept.read_text())
    if set(vhdl) != set(tests):
        problems.append(f"the tests are {sorted(tests)}, recorded are {sorted(vhdl)}")
    not_dumped = re.findall(r"^-- NVC does not dump: (\S+)$", source.read_text(), re.M)
    signals = 0
    for entity in tests.keys() & vhdl.keys():
        path = work / f"{entity}.siox.vcd"
        run([program, tests[entity], "-o", path], work)
        siox = waveform(path, entity)
        signals += len(siox[0])
        problems += compare(siox, vhdl[entity], not_dumped)
    print(f"{'FAILED' if problems else 'ok'}: {name}: {len(tests)} tests, {signals} signals")
    for problem in problems:
        print(f"  {problem}")
    return bool(problems)


def main():
    words = [word for word in sys.argv[1:] if word != "--bless"]
    bless = "--bless" in sys.argv
    if len(words) < 3:
        sys.exit(__doc__)
    sioxc, std, corpus = (Path(word).resolve() for word in words[:3])
    names = words[3:] or sorted(path.stem for path in (corpus / "vhdl").glob("*.vhd"))
    if not names:
        sys.exit(f"no VHDL twins in {corpus / 'vhdl'}")
    failed = 0
    for name in names:
        with tempfile.TemporaryDirectory() as work:
            try:
                failed += check(sioxc, std, corpus, name, Path(work), bless)
            except (RuntimeError, OSError, subprocess.TimeoutExpired) as error:
                print(f"FAILED: {name}: {error}")
                failed += 1
    print(f"{len(names) - failed} of {len(names)} designs have the waveforms of their VHDL twins")
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()
