#!/usr/bin/env bash
# Shared helpers for the packaging scripts. Source this file; do not run it.

# Prints the release version: $FRIEBROGZ_VERSION (leading "v" stripped), else the
# `friebrogz` package version from cargo metadata.
friebrogz_version() {
    local v="${FRIEBROGZ_VERSION:-}"
    if [ -z "$v" ]; then
        v=$(cargo metadata --no-deps --format-version 1 --manifest-path "$1/Cargo.toml" |
            sed -n 's/.*"name":"friebrogz","version":"\([^"]*\)".*/\1/p')
    fi
    v="${v#v}"
    if [ -z "$v" ]; then
        echo "cannot determine version; set FRIEBROGZ_VERSION" >&2
        return 1
    fi
    printf '%s\n' "$v"
}

# Prints an error and exits. On GitHub Actions the message is also an annotation, which the
# check-runs API shows without access to the job log.
die() {
    if [ "${GITHUB_ACTIONS:-}" = true ]; then
        echo "::error::$*"
    fi
    echo "$*" >&2
    exit 1
}
