#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/baml_src"
status=0

fail() {
    echo "type_quiz lint: $1" >&2
    status=1
}

require_paths() {
    local path
    for path in "$@"; do
        if [ ! -e "$path" ]; then
            fail "no $path; a check would otherwise pass by scanning nothing"
            return 1
        fi
    done
}

scan() {
    local description="$1" pattern="$2"
    shift 2
    require_paths "$@" || return 0

    local matches grep_status offenders
    set +e
    matches=$(grep -rnE --include='*.baml' -- "$pattern" "$@" 2>&1)
    grep_status=$?
    set -e

    if [ "$grep_status" -gt 1 ]; then
        printf '%s\n' "$matches" >&2
        fail "could not search for: $description"
        return 0
    fi

    offenders=$(printf '%s' "$matches" | grep -vE '^[^:]+:[0-9]+:[[:space:]]*///?' || true)
    if [ -n "$offenders" ]; then
        printf '%s\n' "$offenders" >&2
        fail "$description"
    fi
}

scan "the stdlib random package is banned; draw from root.engine.Seed" \
    'baml\.random' engine algebra bank conformance harness main.baml

scan "engine must not reference algebra, bank, or conformance" \
    'root\.(algebra|bank|conformance)([^[:alnum:]_]|$)' engine
scan "algebra must not reference bank or conformance" \
    'root\.(bank|conformance)([^[:alnum:]_]|$)' algebra
scan "bank must not reference conformance" \
    'root\.conformance([^[:alnum:]_]|$)' bank

scan "wildcard match arms are banned outside engine" \
    '(^|[^[:alnum:]_])_[[:space:]]*(if[^,]*)?=>' algebra bank conformance harness main.baml

exit $status
