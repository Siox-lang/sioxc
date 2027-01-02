#!/usr/bin/env bash
# Native and direct Siox DWARF debugger smoke checks, including waveform parity.
# On the shared host: bash scripts/guarded-run.sh bash scripts/test-gdb.sh
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
corpus=${1:-/home/max/siox-tests}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
command -v gdb >/dev/null
cargo build --locked --manifest-path "$root/Cargo.toml" --bin sioxc
compiler="${CARGO_TARGET_DIR:-$root/target}/debug/sioxc"

read -r -d '' check <<'PYTHON' || true
import gdb, os

design = os.environ['SIOX_GDB_DESIGN']
debug = os.environ['SIOX_GDB_DEBUG'] == '1'
# What a test writes reaches the design when its process waits, so the wide
# design is read at the second wait: its first stimulus has settled by then.
wait = gdb.Breakpoint('sx_runtime_suspend_time')
wait.ignore_count = 2 if design == 'fifo' else 1
gdb.execute('run')
assert gdb.selected_frame().name() == 'sx_runtime_suspend_time'
trace = gdb.execute('backtrace', to_string=True)
assert 'sx_runtime_run_test' in trace, trace
assert (os.path.basename(os.environ['SIOX_GDB_SOURCE']) if debug else 'sx.process') in trace, trace
print(trace)

def value(expression):
    return int(gdb.parse_and_eval(expression))

time = value('(unsigned long long)sx_runtime_now()')
assert time == (11000000 if design == 'fifo' else 1000000), time
count = value('*(unsigned int*)&sx_wave_signal_count')
signals = {}
for index in range(count):
    name = gdb.parse_and_eval(f'((char**)&sx_wave_signal_names)[{index}]').string()
    signal = value(f'((unsigned int*)&sx_wave_signal_ids)[{index}]')
    width = value(f'((unsigned int*)&sx_wave_signal_widths)[{index}]')
    signals.setdefault(name, []).append((signal, width))
for name, expected in ({'count': 1, 'dout': 11} if design == 'fifo' else {'y': 1 << 64}).items():
    assert name in signals, name
    for signal, width in signals[name]:
        words = [value(f'(unsigned long long)sx_read_word({signal}, {word})')
                 for word in range((width + 63) // 64)]
        actual = sum(word << (64 * index) for index, word in enumerate(words))
        assert actual == expected, (name, width, words, expected)
        print(f'{design}: {name}, {width} bits, words={words}, time={time} fs')

if debug:
    gdb.selected_frame().older().select()
    expected = {'FifoTest::d::count': 1, 'FifoTest::d::dout': 11} if design == 'fifo' else {
        'WideTest::dut::y': 1 << 64, 'WideTest::wide_box.value': (1 << 128) - 1,
        'WideTest::narrow_box.value': (1 << 80) - 1,
        'WideTest::local_words[0]': (1 << 128) - 1, 'WideTest::local_words[1]': 1,
    }
    for name, expected in expected.items():
        assert value(name) == expected, name
else:
    assert gdb.lookup_symbol('head')[0] is None
    try:
        gdb.execute('break ' + os.environ['SIOX_GDB_SOURCE'] + ':24', to_string=True)
    except gdb.error as error:
        print('Expected unavailable source breakpoint without --debug:', error)
    else:
        raise AssertionError('ordinary build unexpectedly contains source debug metadata')

# Use the actual entry table rather than guessed process symbol spellings.
process = value('*(unsigned int*)&sx_current_process')
entry = value(f'((void**)&sx_process_entries)[{process}]')
wait.delete()
process_break = gdb.Breakpoint(f'*{entry}')
gdb.execute('continue')
assert value('$pc') == entry
gdb.execute('x/i $pc')
gdb.execute('stepi')
assert value('$pc') != entry
process_break.delete()
if debug:
    # A real source breakpoint, not a breakpoint on an ABI symbol.
    line = 26 if design == 'fifo' else 76
    source_break = gdb.Breakpoint(os.environ['SIOX_GDB_SOURCE'] + ':' + str(line))
    gdb.execute('continue')
    location = gdb.selected_frame().find_sal()
    assert os.path.realpath(location.symtab.fullname()) == os.environ['SIOX_GDB_SOURCE']
    assert location.line == line, location.line
    gdb.execute('next')
    assert gdb.selected_frame().find_sal().line > 0
    source_break.delete()
gdb.execute('continue')
assert value('$_exitcode') == 0
PYTHON

for design in fifo wide; do
    source="$corpus/${design}_test.siox"
    binary="$work/$design"
    "$compiler" --std "$root/std" --test "$source" -o "$binary"
    "$binary" -o "$work/$design.baseline.vcd"
    for debug in 0 1; do
        if [[ "$debug" == 1 ]]; then
            binary="$work/$design.debug"
            "$compiler" --std "$root/std" --test --debug "$source" -o "$binary"
        fi
        SIOX_GDB_DESIGN="$design" SIOX_GDB_SOURCE="$source" SIOX_GDB_DEBUG="$debug" \
            gdb -nx -q --batch "$binary" \
            -ex 'set disable-randomization off' -ex 'set breakpoint pending off' \
            -ex "set args -o $work/$design.$debug.debugger.vcd" -ex "python $check"
        cmp "$work/$design.baseline.vcd" "$work/$design.$debug.debugger.vcd"
        echo "$design (debug=$debug): GDB breakpoints/inspection/stepping and VCD parity passed"
    done
done

# Assignments that run together keep a step each: `next` out of one register
# stops at the next one, and each shows its value.
cat > "$work/steps.siox" <<'SIOX'
module steps;
use std::logic::Bit;
use std::bits::unsigned;
entity E { clk: Bit in, d: unsigned<8> in }
impl E {
    let a: unsigned<8> = 1;
    let b: unsigned<8> = 2;
    process {
        if clk.rising() {
            a = d;
        }
    }
    process {
        if clk.rising() {
            b = a;
        }
    }
}
#[test] entity T {}
impl T {
    let clk: Bit = '0';
    let d: unsigned<8> = 7;
    let e: E = { .clk = clk, .d = d };
    process {
        await 1ns; clk = '1';
        await 1ns; clk = '0';
        await 1ns; clk = '1';
        await 1ns;
    }
}
SIOX
"$compiler" --std "$root/std" --test --debug "$work/steps.siox" -o "$work/steps"
read -r -d '' steps <<'PYTHON' || true
import gdb
def line():
    return gdb.selected_frame().find_sal().line
def signal(name):
    return int(gdb.parse_and_eval('T::e::' + name))
first = gdb.Breakpoint('steps.siox:10')
gdb.execute('run')
assert line() == 10 and (signal('a'), signal('b')) == (1, 2), line()
assert 'together' in gdb.execute('backtrace', to_string=True)
gdb.execute('next')
assert line() == 13, line()
second = gdb.Breakpoint('steps.siox:15')
gdb.execute('continue')
assert line() == 15, line()
gdb.execute('continue')
assert line() == 10 and (signal('a'), signal('b')) == (7, 1), (line(), signal('a'), signal('b'))
gdb.execute('continue')
assert line() == 15, line()
gdb.execute('continue')
assert int(gdb.parse_and_eval('$_exitcode')) == 0
PYTHON
gdb -nx -q --batch "$work/steps" -ex 'set debuginfod enabled off' -ex "python $steps"
echo "steps: each of two registers that run together has its own"

# Assignments of one group, across delta cycles, keep a step each too, and each
# has its value before the next begins.
cat > "$work/group.siox" <<'SIOX'
module group;
use std::logic::Bit;
use std::bits::unsigned;
entity E { clk: Bit in, d: unsigned<8> in }
impl E {
    let a: unsigned<8>;
    let b: unsigned<8>;
    let c: unsigned<8>;
    let r: unsigned<8> = 0;
    c = b + 3;
    a = d + 1;
    b = a + 2;
    process {
        if clk.rising() {
            r = c;
        }
    }
}
#[test] entity T {}
impl T {
    let clk: Bit = '0';
    let d: unsigned<8> = 10;
    let e: E = { .clk = clk, .d = d };
    process {
        await 1ns; d = 20;
        await 1ns; clk = '1';
        await 1ns;
    }
}
SIOX
"$compiler" --std "$root/std" --test --debug "$work/group.siox" -o "$work/group"
read -r -d '' group <<'PYTHON' || true
import gdb
def line():
    return gdb.selected_frame().find_sal().line
def values():
    return tuple(int(gdb.parse_and_eval('T::e::' + name)) for name in 'abc')
# In the first moment each runs by itself; from the second on as a group.
gdb.Breakpoint('group.siox:26')
gdb.execute('run')
gdb.execute('delete')
for at in (10, 11, 12):
    gdb.Breakpoint('group.siox:%d' % at)
# A breakpoint on a line stops where the group calls the assignment, and in it.
gdb.execute('continue')
assert line() == 11 and values() == (11, 13, 16), (line(), values())
assert 'together' in gdb.execute('backtrace', to_string=True)
gdb.execute('continue')
assert line() == 11 and values() == (11, 13, 16), (line(), values())
gdb.execute('continue')
assert line() == 12 and values() == (21, 13, 16), (line(), values())
gdb.execute('delete')
gdb.execute('next')
assert line() == 10 and values() == (21, 23, 16), (line(), values())
gdb.Breakpoint('group.siox:15')
gdb.execute('continue')
assert line() == 15 and values() == (21, 23, 26), (line(), values())
gdb.execute('delete')
gdb.execute('continue')
assert int(gdb.parse_and_eval('$_exitcode')) == 0
PYTHON
gdb -nx -q --batch "$work/group" -ex 'set debuginfod enabled off' -ex "python $group"
echo "group: each assignment of a group has its own step and value"
