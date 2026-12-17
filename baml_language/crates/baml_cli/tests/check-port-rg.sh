#!/usr/bin/env bash
# Usage: bash crates/baml_cli/tests/check-port-rg.sh target/debug/baml-cli /path/to/ripgrep-16.0.0
set -euo pipefail
cli="$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")"
source_dir="$(cd "$2" && pwd -P)"
work="$(mktemp -d "${TMPDIR:-/tmp}/port-rg.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
export BAML_CLI_ALLOW_DIRECT=1 BAML_TELEMETRY=off
unset RIPGREP_CONFIG_PATH

cargo +nightly-2026-09-11 build --quiet --locked --bin rg \
    --manifest-path "$source_dir/Cargo.toml" --target-dir "$work/original"
"$cli" port "$source_dir" --bin rg --function main --out-dir "$work/project"
"$cli" pack main --native --project-dir "$work/project" -o "$work/ported"

# Cargo sets CARGO_BIN_EXE_rg when launching the test harness. Override it
# in the runner so the unmodified upstream tests invoke the packed program.
PORTED_RG="$work/ported" cargo +nightly-2026-09-11 test --quiet --locked \
    --manifest-path "$source_dir/Cargo.toml" --target-dir "$work/original" \
    -p ripgrep --test integration \
    --config 'target."cfg(all())".runner = ["sh", "-c", "export CARGO_BIN_EXE_rg=\"$PORTED_RG\"; exec \"$@\"", "rg-test"]' \
    -- --test-threads 4

mkdir "$work/corpus"
cd "$work/corpus"
printf 'dog\ncat\n' > a
printf 'cat\n' > b
printf 'cat\ndog\n' > ../stdin

compare() {
    local expected=0 actual=0
    ../original/debug/rg "$@" < ../stdin > ../expected 2> ../rust.err || expected=$?
    ../ported "$@" < ../stdin > ../actual 2> ../ported.err || actual=$?
    if [[ "$expected" != "$actual" ]]; then
        echo "$*: expected status $expected, got $actual" >&2
        exit 1
    fi
    if [[ "$1" == --files ]]; then
        # Parallel traversal does not promise a path order.
        sort -o ../expected ../expected
        sort -o ../actual ../actual
    fi
    diff -u ../expected ../actual
    diff -u ../rust.err ../ported.err
    echo "PASS $* (status $actual)"
}

compare --version
compare --help
compare -n dog a
compare --null --files --threads 1
compare --null-data dog
compare --regexp dog --regexp cat a
compare --nonexistent
compare --mmap --regexp dog --threads 1
compare --regexp frog --threads 2
compare --regexp dog --threads 2
compare --quiet --regexp dog
compare --count --regexp dog
compare --files --threads 1
compare --files --threads 2
