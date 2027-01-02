#!/usr/bin/env bash
# Run what CI runs, in CI's order, and report by exit code.
#
# Checking `cargo clippy | grep '^error'` does not work: clippy colours its
# output, so the escape sequence sits before `error` and the grep silently
# matches nothing. CI was red for four commits behind a check that looked
# clean locally for exactly that reason. Trust exit codes, not greps.
#
# Lints differ between compiler releases, so running them on a *newer*
# toolchain than CI is not the check CI runs: `only_used_in_recursion` fires
# on the pinned 1.90 and not on 1.96, so a clean local gate went red upstream.
# Take the pin straight from the workflow so the two cannot drift.
set -uo pipefail
corpus="${1:-$(dirname "$0")/../../siox-tests}"
fail=0
pin=$(grep -oE 'rust-toolchain@[0-9]+\.[0-9]+(\.[0-9]+)?' \
    "$(dirname "$0")/../.github/workflows/ci.yml" | head -1 | cut -d@ -f2)
if [ -n "$pin" ] && rustup toolchain list 2>/dev/null | grep -q "^${pin}-"; then
    cargo=(cargo "+$pin")
    # The test and corpus scripts call plain `cargo`; keep them on the pin.
    export RUSTUP_TOOLCHAIN="$pin"
else
    cargo=(cargo)
    echo "warning: CI pins Rust ${pin:-<unknown>}; this run uses the default" \
         "toolchain, whose lints differ. rustup toolchain install ${pin:-1.90.0}"
fi
# How long a step took, as `1m05s`.
duration() {
    local seconds="$1"
    if [ "$seconds" -ge 60 ]; then
        printf '%dm%02ds' $((seconds / 60)) $((seconds % 60))
    else
        printf '%ds' "$seconds"
    fi
}
# What a running step is doing, read from its log: the test binary running
# (of all of them) and the failures so far for `cargo test`, the case for the
# corpus and snapshot runs, else the crate being compiled.
tests_total=$(( $(ls "$(dirname "$0")"/../tests/*.rs 2>/dev/null | wc -l) + 3 ))
progress() {
    local log="$1"
    local last
    last=$(grep -aE '^ *(Compiling|Checking) |^ *Running |^ *Doc-tests |^case [0-9]+/[0-9]+|^(ok|FAIL|FAILED): '         "$log" 2>/dev/null | tail -1)
    case "$last" in
    *Running*|*Doc-tests*)
        local started failed current
        started=$(grep -acE '^ *(Running|Doc-tests) ' "$log")
        failed=$(grep -acE '^test .* FAILED$|^test result: FAILED' "$log")
        current=$(sed -E 's/^ *(Running (unittests )?|Doc-tests )//; s/ \(.*//' <<<"$last")
        printf '%s %d/%d' "$current" "$started" "$tests_total"
        [ "$failed" -gt 0 ] && printf ', %d failing' "$failed"
        ;;
    *Compiling*|*Checking*)
        sed -E 's/^ *//; s/ v[0-9].*//' <<<"$last"
        ;;
    *) printf '%s' "$last" ;;
    esac
}
step() {
    local name="$1"; shift
    local log=/tmp/ci-local.log
    # Optional retained per-stage evidence. The shared scratch log otherwise
    # overwrites an earlier corpus failure as soon as the bitpack step starts.
    if [ -n "${SIOX_CI_LOG_DIR:-}" ]; then
        if ! mkdir -p "$SIOX_CI_LOG_DIR"; then
            fail=1
            return 1
        fi
        local file="${name//[^a-zA-Z0-9]/_}"
        log="$SIOX_CI_LOG_DIR/$file.log"
    fi
    local start=$SECONDS
    "$@" >"$log" 2>&1 &
    local pid=$!
    trap 'kill "$pid" 2>/dev/null; exit 130' INT TERM
    # On a terminal, a live line: elapsed time and what the step is doing.
    # Redirected (a log file), only the result line is written.
    if [ -t 1 ]; then
        while kill -0 "$pid" 2>/dev/null; do
            printf '\r\033[K%-44s %s  %s' "$name" "$(duration $((SECONDS - start)))" \
                "$(progress "$log" | cut -c1-60)"
            sleep 1
        done
        printf '\r\033[K'
    fi
    wait "$pid"
    local status=$?
    trap - INT TERM
    local took
    took=$(duration $((SECONDS - start)))
    printf '%-44s ' "$name"
    if [ "$status" -eq 0 ]; then
        echo "ok    ($took)"
        return 0
    fi
    echo "FAIL  ($took)"
    # What failed first (a corpus case, a panicking test), which the progress
    # lines can push out of the tail, then the tail.
    grep -aE '^FAILED: |panicked at |^error(\[|:)|^test result: FAILED' "$log" \
        | head -12 | sed 's/^/  ! /'
    tail -20 "$log" | sed 's/^/    /'
    fail=1
    return 1
}
# Tests that need one of these pass without it, and `cargo test` hides what a
# passing test prints: half of the co-simulation tests were left out of a green
# run for want of Icarus, and nothing said so.
missing=()
for program in clang gdb llvm-dwarfdump nvc iverilog; do
    command -v "$program" >/dev/null || missing+=("$program")
done
"${SIOX_COCOTB_PYTHON:-python3}" -c \
    'import cocotb, sys; sys.exit(not cocotb.__version__.startswith("2."))' \
    2>/dev/null || missing+=("cocotb 2 (SIOX_COCOTB_PYTHON names a Python that has it)")
say_missing() {
    local program
    for program in "${missing[@]}"; do
        echo "NOT TESTED: what needs $program, which is not found"
    done
}
say_missing
step "fmt"                       "${cargo[@]}" fmt --all --check
step "registry ratchet"          python3 "$(dirname "$0")/check_registries.py"
step "diagnostic runners"        python3 -m unittest discover -s "$(dirname "$0")" -p '*_test.py' -v
step "Phase 1 example artifacts" python3 "$(dirname "$0")/check-phase1-examples.py" "$corpus"
step "check (frontend only)"     "${cargo[@]}" check --locked --no-default-features --lib
step "clippy (frontend only)"    "${cargo[@]}" clippy --locked --no-default-features --lib -- -D warnings
# The corpus steps run the *binary on disk*. If the build failed, that binary
# is whatever the last good build left there, and the corpus would report on
# code that is no longer in the tree — a green line for a red run.
built=0
step "build" "${cargo[@]}" build --locked && built=1
# Test binaries run several at a time (scripts/test-parallel.sh).
step "test"                      bash "$(dirname "$0")/test-parallel.sh" --locked
step "test (bitpack)"            bash "$(dirname "$0")/test-parallel.sh" --locked --features bitpack
step "clippy (all targets)"      "${cargo[@]}" clippy --locked --all-targets --all-features -- -D warnings
if [ "$built" = 1 ]; then
    step "corpus"                bash "$(dirname "$0")/test-corpus.sh" "$corpus"
    step "diagnostic snapshots"  bash "$(dirname "$0")/test-ui.sh" "$corpus"
    step "JSON diagnostics"      bash "$(dirname "$0")/test-json.sh" "$corpus"
    SIOXC_FEATURES=bitpack \
    step "corpus (bitpack)"      bash "$(dirname "$0")/test-corpus.sh" "$corpus"
    SIOXC_FEATURES=bitpack \
    step "diagnostic snapshots (bitpack)" bash "$(dirname "$0")/test-ui.sh" "$corpus"
    SIOXC_FEATURES=bitpack \
    step "JSON diagnostics (bitpack)" bash "$(dirname "$0")/test-json.sh" "$corpus"
else
    printf '%-44s %s\n' "corpus" "SKIPPED (build failed; the binary on disk is stale)"
fi
say_missing
exit $fail
