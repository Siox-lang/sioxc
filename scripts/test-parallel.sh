#!/usr/bin/env bash
# `cargo test`, with the test binaries run several at a time.
#
# `cargo test` runs its ~380 binaries one after another, and most of their
# time is siox compiles on a single core, so a 12-core machine sat ~10 cores
# idle. Concurrency is binaries x threads per binary; each in-flight test is
# roughly one compile, so it is bounded for memory, not just cores. Scratch
# paths are per process (`std::process::id()`), so binaries do not collide.
#
#   SIOX_TEST_JOBS (default 4) binaries at once, RUST_TEST_THREADS (default 2)
#   tests inside each. Extra arguments go to cargo (`--features bitpack`).
set -uo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
jobs=${SIOX_TEST_JOBS:-4}
export RUST_TEST_THREADS=${RUST_TEST_THREADS:-2}
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT

cargo test "$@" --no-run || exit 1
cargo test "$@" --no-run --message-format=json 2>/dev/null | python3 -c '
import json, sys
for line in sys.stdin:
    try:
        message = json.loads(line)
    except ValueError:
        continue
    if message.get("reason") == "compiler-artifact" and message.get("executable") \
            and message.get("profile", {}).get("test"):
        print(message["executable"])
' >"$out/binaries"
total=$(wc -l <"$out/binaries")
[ "$total" -gt 0 ] || { echo "no test binaries" >&2; exit 1; }

run() {
    local binary=$1 out=$2 name
    name=$(basename "$binary")
    "$binary" >"$out/$name.log" 2>&1
    echo $? >"$out/$name.status"
    # One whole log at a time, so ci-local.sh's greps see unmixed lines.
    flock "$out/.print" sh -c 'echo "     Running $1"; cat "$2"' _ "$name" "$out/$name.log"
}
export -f run
xargs -a "$out/binaries" -P "$jobs" -I{} bash -c 'run "$1" "$2"' _ {} "$out"

status=0
failed=()
while read -r binary; do
    name=$(basename "$binary")
    if [ "$(cat "$out/$name.status" 2>/dev/null)" != 0 ]; then
        failed+=("$name")
        status=1
    fi
done <"$out/binaries"
cargo test "$@" --doc -q || status=1
echo "$total test binaries, ${#failed[@]} failed${failed:+: ${failed[*]}}"
exit "$status"
