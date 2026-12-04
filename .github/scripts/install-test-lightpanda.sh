#!/usr/bin/env bash
set -euo pipefail

bin="$RUNNER_TEMP/scout-test-bin"
mkdir -p "$bin"
curl --fail --silent --show-error --location --retry 3 \
  https://github.com/lightpanda-io/browser/releases/download/1.0.6/lightpanda-x86_64-linux \
  --output "$bin/lightpanda"
echo "a9bff4c0b8498433cd16d8165a5e5b47181e5690d4c8e1f011d601f1f2e8a467  $bin/lightpanda" | sha256sum --check
chmod +x "$bin/lightpanda"
echo "$bin" >> "$GITHUB_PATH"
