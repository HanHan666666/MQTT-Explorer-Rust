#!/usr/bin/env bash
set -euo pipefail

packaging=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
app_id=io.github.hanhan666666.MQTTExplorerRust
share="$work/share"
desktop="$share/applications/$app_id.desktop"
icon="$share/icons/hicolor/256x256/apps/$app_id.png"
mkdir -p "$(dirname -- "$desktop")" "$(dirname -- "$icon")"
cp "$packaging/linux/$app_id.desktop" "$desktop"
sh "$packaging/extract-icon.sh" > "$work/original.png"
cp "$work/original.png" "$icon"
verify=(sh "$packaging/linux/verify-icon.sh" "$share")
"${verify[@]}"

reject() {
    if "${verify[@]}" > "$work/check.log" 2>&1 || ! grep -Fq "$1" "$work/check.log"; then
        cat "$work/check.log" >&2
        printf 'Expected icon verification to fail with: %s\n' "$1" >&2
        exit 1
    fi
}

mv -- "$icon" "$work/missing.png"
reject 'Missing or different application icon'
printf 'wrong icon\n' > "$icon"
reject 'Missing or different application icon'
mv -- "$work/missing.png" "$icon"
sed 's/^Icon=.*/Icon=network-workgroup/' "$packaging/linux/$app_id.desktop" > "$desktop"
reject 'Desktop entry does not exclusively reference the approved icon'
cp "$packaging/linux/$app_id.desktop" "$desktop"
printf '\nIcon[en_US]=network-workgroup\n' >> "$desktop"
reject 'Desktop entry does not exclusively reference the approved icon'
sed '/^Icon=/d' "$packaging/linux/$app_id.desktop" > "$desktop"
printf '\n[Desktop Action Other]\nIcon=%s\n' "$app_id" >> "$desktop"
reject 'Desktop entry does not exclusively reference the approved icon'
cp "$packaging/linux/$app_id.desktop" "$desktop"
mkdir -p "$share/icons/hicolor/scalable/apps"
touch "$share/icons/hicolor/scalable/apps/$app_id.svg"
reject 'Unexpected alternate application icons'

bash "$packaging/macos/icon.sh" > "$work/AppIcon.icns"
python3 - "$packaging/../apps/desktop/resources/app.ico" "$work/AppIcon.icns" <<'PY'
from pathlib import Path
from struct import unpack_from
from sys import argv

ico = Path(argv[1]).read_bytes()
icns = Path(argv[2]).read_bytes()
size, offset = unpack_from("<II", ico, 14)
if (unpack_from(">4sI4sI", icns) != (b"icns", len(icns), b"ic08", size + 8)
        or icns[16:] != ico[offset:offset + size]):
    raise SystemExit("The ICNS does not contain exactly the original ICO frame.")
print("Verified the unchanged macOS ICNS frame.")
PY
