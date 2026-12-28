#!/usr/bin/env bash
set -euo pipefail

bin="$RUNNER_TEMP/scout-test-bin"
mkdir -p "$bin"
curl --fail --silent --show-error --location --retry 3 \
  https://github.com/lightpanda-io/browser/releases/download/1.0.11/lightpanda-x86_64-linux \
  --output "$bin/lightpanda"
echo "8734662871929c56651670a4ce382d5a08e8aa701db5cff333fff8296a1ec120  $bin/lightpanda" | sha256sum --check
chmod +x "$bin/lightpanda"
echo "$bin" >> "$GITHUB_PATH"
