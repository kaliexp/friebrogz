#!/usr/bin/env bash
# Usage: annotate-log.sh <level> <title> <log-file> [lines]
# Prints the last lines of a log as one GitHub Actions annotation (level: error|warning|notice).
# Job logs need repository access; annotations are public through the check-runs API, so the
# cause of a failed CI step stays readable without it. POSIX tools only (macOS has BSD sed/awk).
set -euo pipefail

usage="usage: annotate-log.sh <level> <title> <log-file> [lines]"
level=${1:?$usage}
title=${2:?$usage}
log=${3:?$usage}
lines=${4:-30}

# Workflow-command escaping: % first, then CR and LF; the title property also escapes , and :.
title=$(printf '%s' "$title" | sed 's/%/%25/g; s/,/%2C/g; s/:/%3A/g')
if [ ! -s "$log" ]; then
    echo "::$level title=$title::(no output in $log)"
    exit 0
fi
body=$(tail -n "$lines" "$log" |
    awk '{ gsub(/%/, "%25"); gsub(/\r/, "%0D"); if (NR > 1) printf "%%0A"; printf "%s", $0 }')
echo "::$level title=$title::$body"
