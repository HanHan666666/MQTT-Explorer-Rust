#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 4 ]]; then
  echo 'Usage: verify.sh UAB STAGED_EXECUTABLE VERSION {x86_64|arm64|loong64}' >&2
  exit 2
fi
uab=$(realpath -e -- "$1")
executable=$(realpath -e -- "$2")
version=$3.0
arch=$4
app=io.github.hanhan666666.MQTTExplorerRust
entry=bin/mqtt-explorer-rust
workspace=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

elf_identity() {
  LC_ALL=C readelf -hW -- "$1" | awk '/^[[:blank:]]*(Class|Machine):/ { print }'
}

expected=$(elf_identity "$executable")
actual=$(elf_identity "$uab")
if [[ -z $expected || $actual != "$expected" ]]; then
  echo "UAB header does not match the staged ELF architecture: $uab" >&2
  exit 1
fi
objcopy -I elf64-little --dump-section "linglong.meta=$work/meta" \
  --dump-section "linglong.bundle=$work/bundle" "$uab" "$work/header"
if ! digest=$(jq -er --arg app "$app" --arg arch "$arch" --arg version "$version" --arg entry "$entry" '
  select(.sections.bundle == "linglong.bundle" and (.digest | type) == "string")
  | select(.layers | length == 1)
  | select(.layers[0].info | .id == $app and .arch == [$arch] and .version == $version
      and .kind == "app" and .module == "binary" and .base == "org.deepin.base/25.2.2"
      and .command == ["/opt/apps/" + $app + "/files/" + $entry])
  | .digest | select(test("^[a-f0-9]{64}$"))' "$work/meta"); then
  echo "Unexpected UAB metadata for $app $arch $version: $uab" >&2
  exit 1
fi
printf '%s  %s\n' "$digest" "$work/bundle" | sha256sum --check
layer=/layers/$app/binary
dump.erofs --cat --path="$layer/files/$entry" "$work/bundle" > "$work/executable"
cmp -- "$executable" "$work/executable"
dump.erofs --cat --path="$layer/files/bin/mqtt-explorer-cli" "$work/bundle" > "$work/cli"
cmp -- "$(dirname -- "$executable")/mqtt-explorer-cli" "$work/cli"
dump.erofs --cat --path="$layer/files/share/doc/mqtt-explorer-rust/SKILL.md" "$work/bundle" > "$work/SKILL.md"
cmp -- "$workspace/skills/mqtt-explorer/SKILL.md" "$work/SKILL.md"
for tree in files entries; do
  share="$work/$tree/share"
  mkdir -p "$share/icons/hicolor/256x256/apps" "$share/applications"
  for asset in "icons/hicolor/256x256/apps/$app.png" "applications/$app.desktop"; do
    dump.erofs --cat --path="$layer/$tree/share/$asset" "$work/bundle" > "$share/$asset"
  done
  sh "$workspace/packaging/linux/verify-icon.sh" "$share"
done
printf 'Verified UAB %s: %s %s, staged executable and application icon match\n' "$app" "$arch" "$version"
