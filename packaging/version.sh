#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
cargo metadata --no-deps --locked --format-version 1 | \
    jq -er '[.packages[] | select(.name == "desktop") | .version] | if length == 1 then .[0] else error("expected the desktop crate") end'
