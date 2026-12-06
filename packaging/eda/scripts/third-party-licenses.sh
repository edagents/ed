#!/usr/bin/env bash
# Write the license notices for everything linked into `eda`.
# Usage: third-party-licenses.sh <output-file>
set -euo pipefail
repo="$(cd "$(dirname "$0")/../../.." && pwd)"
cargo about generate --fail --locked --no-default-features \
  --manifest-path "$repo/crates/ed-cli/Cargo.toml" \
  --config "$repo/packaging/eda/about.toml" \
  "$repo/packaging/eda/about.hbs" > "$1"
test -s "$1"
