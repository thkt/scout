#!/usr/bin/env bash
set -uo pipefail

fail() {
  if [ "${GITHUB_ACTIONS:-}" = "true" ]; then
    echo "::error::$1"
  else
    echo "error: $1" >&2
  fi
  exit 1
}

log=$(mktemp "${TMPDIR:-/tmp}/clippy-strict-XXXXXX") || fail "could not create a temporary file for the clippy log"
trap 'rm -f "$log"' EXIT

cargo clippy "$@" -- -D warnings 2>&1 | tee "$log"
statuses=("${PIPESTATUS[@]}")
if [ "${statuses[0]}" -ne 0 ]; then
  exit "${statuses[0]}"
fi
if [ "${statuses[1]}" -ne 0 ]; then
  fail "could not write the clippy log"
fi

grep -E -- '--> .*clippy\.toml:[0-9]+:[0-9]+' "$log"
case $? in
  0) fail "clippy reported a diagnostic in clippy.toml" ;;
  1) ;;
  *) fail "could not read the clippy log" ;;
esac
