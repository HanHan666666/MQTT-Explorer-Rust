#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 2 || $# -gt 4 ]]; then
    echo 'Usage: stage.sh EXECUTABLE NEW_STAGE_DIRECTORY [gnu|musl] [x86_64|aarch64|loong64]' >&2
    exit 2
fi

export LC_ALL=C
executable=$(realpath -e -- "$1")
stage=$(realpath -m -- "$2")
libc=${3:-gnu}
linux_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
workspace=$(cd -- "$linux_dir/../.." && pwd)
app_id=io.github.hanhan666666.MQTTExplorerRust

source "$linux_dir/architecture.sh"
linux_validate_elf "$executable" "$libc" "${4:-x86_64}"

notices=${THIRD_PARTY_NOTICES:-"$workspace/THIRD-PARTY-NOTICES"}
if [[ -n ${THIRD_PARTY_NOTICES:-} && ! -f "$notices" ]]; then
    echo "THIRD_PARTY_NOTICES is not a file: $notices" >&2
    exit 1
fi

mkdir -- "$stage"
install -Dm755 "$executable" "$stage/usr/bin/mqtt-explorer-rust"
install -Dm644 "$linux_dir/$app_id.desktop" "$stage/usr/share/applications/$app_id.desktop"
doc="$stage/usr/share/doc/mqtt-explorer-rust"
install -Dm644 "$workspace/docs/UI.md" "$doc/USER-GUIDE.md"
install -Dm644 "$workspace/packaging/EVALUATION.md" "$doc/EVALUATION.md"
install -m644 "$workspace/LICENSE" "$doc/LICENSE"
if [[ -f "$notices" ]]; then
    install -m644 "$notices" "$doc/THIRD-PARTY-NOTICES"
fi
