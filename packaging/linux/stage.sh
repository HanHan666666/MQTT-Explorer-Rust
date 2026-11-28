#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 && $# != 3 ]]; then
    echo 'Usage: stage.sh EXECUTABLE NEW_STAGE_DIRECTORY [gnu|musl]' >&2
    exit 2
fi

export LC_ALL=C
executable=$(realpath -e -- "$1")
stage=$(realpath -m -- "$2")
libc=${3:-gnu}
linux_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
workspace=$(cd -- "$linux_dir/../.." && pwd)
app_id=io.github.hanhan666666.MQTTExplorerNext

case "$libc" in
    gnu) interpreter=/lib64/ld-linux-x86-64.so.2 ;;
    musl) interpreter=/lib/ld-musl-x86_64.so.1 ;;
    *) echo "Unsupported Linux libc: $libc" >&2; exit 2 ;;
esac

if [[ ! -f "$executable" ]] || ! elf_headers=$(readelf -hlW -- "$executable"); then
    echo "Could not read ELF headers from $executable" >&2
    exit 1
fi
if ! grep -Eq '^[[:blank:]]*Class:[[:blank:]]+ELF64$' <<< "$elf_headers" ||
    ! grep -Eq '^[[:blank:]]*Machine:.*[Xx]86-64$' <<< "$elf_headers"; then
    echo "Expected a 64-bit x86-64 ELF executable: $executable" >&2
    exit 1
fi
if [[ $elf_headers != *"[Requesting program interpreter: $interpreter]"* ]]; then
    echo "Expected a dynamically linked $libc executable with interpreter $interpreter: $executable" >&2
    exit 1
fi

notices=${THIRD_PARTY_NOTICES:-"$workspace/THIRD-PARTY-NOTICES"}
if [[ -n ${THIRD_PARTY_NOTICES:-} && ! -f "$notices" ]]; then
    echo "THIRD_PARTY_NOTICES is not a file: $notices" >&2
    exit 1
fi

mkdir -- "$stage"
install -Dm755 "$executable" "$stage/usr/bin/mqtt-explorer-next"
install -Dm644 "$linux_dir/$app_id.desktop" "$stage/usr/share/applications/$app_id.desktop"
doc="$stage/usr/share/doc/mqtt-explorer-next"
install -Dm644 "$workspace/docs/UI.md" "$doc/USER-GUIDE.md"
install -Dm644 "$workspace/packaging/EVALUATION.md" "$doc/EVALUATION.md"
install -m644 "$workspace/LICENSE" "$doc/LICENSE"
if [[ -f "$notices" ]]; then
    install -m644 "$notices" "$doc/THIRD-PARTY-NOTICES"
fi
