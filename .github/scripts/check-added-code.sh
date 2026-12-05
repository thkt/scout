#!/usr/bin/env bash
set -euo pipefail

base=${1:?usage: check-added-code.sh <base-commit>}

added=$(mktemp "${TMPDIR:-/tmp}/added-lines-XXXXXX")
trap 'rm -f "$added"' EXIT

git diff --unified=0 --no-color "$base" -- src tests verification | awk '
  /^\+\+\+ / { file = substr($2, 3); next }
  /^@@ / { split($3, start, ","); line = substr(start[1], 2); next }
  /^\+/ { print file ":" line; line++ }
' > "$added"

ast-grep scan --warning --json=stream src tests verification \
  | jq -r '[.file, .range.start.line + 1, .range.end.line + 1, .ruleId, .message] | @tsv' \
  | awk -F'\t' '
      NR == FNR { added[$0]; next }
      {
        for (line = $2; line <= $3; line++) {
          if (($1 ":" line) in added) {
            printf "%s:%s: [%s] %s\n", $1, $2, $4, $5
            found = 1
            break
          }
        }
      }
      END { exit found }
    ' "$added" -
