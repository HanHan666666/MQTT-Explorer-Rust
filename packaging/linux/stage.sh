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

if [[ ! -f "$executable" ]] ||
    ! readelf -h "$executable" | grep -Eq 'Machine:.*(X86-64|x86-64)' ||
    ! readelf -lW "$executable" | grep -Fq "[Requesting program interpreter: $interpreter]"; then
    echo "Expected an x86-64 $libc executable: $executable" >&2
    exit 1
fi

mkdir -- "$stage"
install -Dm755 "$executable" "$stage/usr/bin/mqtt-explorer-next"
install -Dm644 "$linux_dir/$app_id.desktop" "$stage/usr/share/applications/$app_id.desktop"
doc="$stage/usr/share/doc/mqtt-explorer-next"
install -Dm644 "$workspace/docs/UI.md" "$doc/USER-GUIDE.md"
install -Dm644 "$workspace/packaging/EVALUATION.md" "$doc/EVALUATION.md"
for notice in LICENSE THIRD-PARTY-NOTICES; do
    if [[ -f "$workspace/$notice" ]]; then
        install -m644 "$workspace/$notice" "$doc/$notice"
    fi
done
