#!/usr/bin/env bash
set -euo pipefail

workspace=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
icon=$workspace/apps/desktop/resources/app.ico
expected=415cbfa589765b3fb5d599bf8dbd63b78cfdd3045c5be9436b8e304e53a0847a
if ! printf '%s  %s\n' "$expected" "$icon" | sha256sum --check --status; then
    echo 'The checked-in application ICO does not match the approved single-frame source.' >&2
    exit 1
fi
tail -c +23 -- "$icon"
