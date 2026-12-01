#!/bin/sh
set -eu

fail() { printf '%s\n' "$*" >&2; exit 1; }

[ "$#" -ge 1 ] && [ "$#" -le 2 ] || fail 'Usage: verify-icon.sh SHARE_DIRECTORY [DESKTOP_ID]'
share=$1
app_id=${2:-io.github.hanhan666666.MQTTExplorerRust}
case $app_id in *[!a-zA-Z0-9._-]*) fail 'Invalid desktop ID.' ;; esac
desktop="$share/applications/$app_id.desktop"
icon="$share/icons/hicolor/256x256/apps/$app_id.png"
packaging=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd -P)

[ -f "$desktop" ] || fail "Missing desktop entry: $desktop"
awk -v expected="Icon=$app_id" '
    /^\[/ { main = ($0 == "[Desktop Entry]") }
    /^[[:space:]]*Icon(\[[^]]+\])?[[:space:]]*=/ {
        if (!main || $0 != expected) bad = 1
        icons++
    }
    END { exit (bad || icons != 1) }
' "$desktop" ||
    fail "Desktop entry does not exclusively reference the approved icon: $desktop"
expected=$(mktemp)
trap 'rm -f -- "$expected"' 0
sh "$packaging/extract-icon.sh" > "$expected"
[ -f "$icon" ] && cmp -s "$expected" "$icon" || fail "Missing or different application icon: $icon"
alternatives=$(find -H "$share/icons" -name "$app_id.*" ! -path "$icon" -print)
[ -z "$alternatives" ] || fail "Unexpected alternate application icons: $alternatives"
printf 'Verified the application icon in %s\n' "$share"
