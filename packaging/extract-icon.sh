#!/bin/sh
set -eu

workspace=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd -P)
icon=$workspace/apps/desktop/resources/app.ico
expected=415cbfa589765b3fb5d599bf8dbd63b78cfdd3045c5be9436b8e304e53a0847a
if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum < "$icon")
else
    actual=$(shasum -a 256 < "$icon")
fi
if [ "${actual%% *}" != "$expected" ]; then
    echo 'The checked-in application ICO does not match the approved single-frame source.' >&2
    exit 1
fi
tail -c +23 "$icon"
