#!/usr/bin/env bash
set -uo pipefail

corpus=${1:-/home/max/siox-tests}
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# `SIOXC_FEATURES=bitpack ./test-corpus.sh` runs the whole corpus against an
# alternate value representation. That backend was only ever reached by the
# unit tests; the corpus is what actually exercises it end to end.
features=${SIOXC_FEATURES:-}
cargo_args=(-q --manifest-path "$root/Cargo.toml" --bin sioxc)
[[ -n "$features" ]] && cargo_args+=(--features "$features")
# Built once and called directly: `cargo run` per call re-checked the build
# three or four times per case.
cargo build "${cargo_args[@]}" || exit 1
sioxc=$(cargo build "${cargo_args[@]}" --message-format=json 2>/dev/null | python3 -c '
import json, sys
for line in sys.stdin:
    try:
        message = json.loads(line)
    except ValueError:
        continue
    if message.get("reason") == "compiler-artifact" and message.get("executable"):
        print(message["executable"])
')
[[ -x "$sioxc" ]] || { echo "no sioxc binary" >&2; exit 1; }
debug_flag=
[[ "${SIOXC_DEBUG:-0}" == 1 ]] && debug_flag=--debug
# Cases run several at a time (SIOX_CORPUS_JOBS, default 8): each is one
# single-threaded compile plus a run, writing only its own `$tmp/$name*`.
jobs=${SIOX_CORPUS_JOBS:-8}

# `--emit source` must produce source that parses back to the same program,
# and printing must be idempotent (spec Stage 2). Compiling and running a
# corpus file never exercises the printer, so three files silently printed
# broken string literals until this was checked.
roundtrip() {
    local source=$1 name=$2
    local one="$tmp/$name.print1.siox" two="$tmp/$name.print2.siox"
    "$sioxc" --std "$root/std" --emit source "$source" >"$one" 2>/dev/null || return 0
    "$sioxc" --std "$root/std" --emit source "$one" >"$two" || {
        echo "  printed source does not re-parse" >&2
        return 1
    }
    cmp -s "$one" "$two" || {
        echo "  printing is not idempotent" >&2
        return 1
    }
}

# One case: compile (and for a test, run it and check its waveform), then
# round-trip the printer. Its output goes to `$tmp/$name.log`, printed whole.
run_case() {
    local source=$1 name binary vcd status=0
    name=$(basename "${source%.siox}")
    binary="$tmp/$name"
    vcd="$tmp/$name.vcd"
    {
        if grep -q '#\[test\]' "$source"; then
            "$sioxc" --std "$root/std" --test $debug_flag "$source" -o "$binary"
        else
            "$sioxc" "$source" --std "$root/std" --emit metadata
        fi \
            && { [[ ! -e "$binary" ]] || "$binary" -o "$vcd"; } \
            && { [[ ! -e "$binary" ]] || python3 "$root/scripts/check-vcd.py" "$vcd" --profile "$name"; } \
            && roundtrip "$source" "$name"
    } >"$tmp/$name.log" 2>&1 || status=1
    [[ "$status" == 0 ]] || echo "FAILED: $source" >>"$tmp/$name.log"
    echo "$status" >"$tmp/$name.status"
    # Progress for `ci-local.sh`'s live line, then the case's own output.
    flock "$tmp/.print" sh -c 'echo "case: $1"; cat "$2"' _ "$name" "$tmp/$name.log"
}
export -f run_case roundtrip
export sioxc root tmp debug_flag

sources=("$corpus"/*.siox)
printf '%s\0' "${sources[@]}" | xargs -0 -P "$jobs" -I{} bash -c 'run_case "$1"' _ {}

passed=0
failed=0
for source in "${sources[@]}"; do
    name=$(basename "${source%.siox}")
    if [[ "$(cat "$tmp/$name.status" 2>/dev/null)" == 0 ]]; then
        passed=$((passed + 1))
    else
        echo "FAILED: $source" >&2
        failed=$((failed + 1))
    fi
done

# The designs with a VHDL twin: their waveforms against NVC's.
if ! python3 "$root/scripts/compare-vhdl.py" "$sioxc" "$root/std" "$corpus"; then
    echo "FAILED: waveforms of the VHDL twins" >&2
    failed=$((failed + 1))
fi

echo "$passed passed; $failed failed"
test "$failed" -eq 0
