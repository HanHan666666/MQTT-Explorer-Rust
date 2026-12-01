#!/usr/bin/env bash
set -euo pipefail
umask 022

if [[ $# != 3 ]]; then
    echo 'Usage: package.sh STAGE VERSION OUTPUT_DIRECTORY' >&2
    exit 2
fi

stage=$(realpath -e -- "$1")
version=$2
output=$(realpath -m -- "$3")
name=mqtt-explorer-rust
recipe_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
export LC_ALL=C
[[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || {
    echo 'VERSION must be MAJOR.MINOR.PATCH.' >&2; exit 2;
}
[[ $(id -u) == 0 && $(apk --print-arch) == x86_64 ]] || {
    echo 'Run as root in an x86_64 Alpine environment.' >&2; exit 1;
}
executable=$stage/usr/bin/$name
if [[ ! -f "$executable" || ! -x "$executable" ]] || ! elf_headers=$(readelf -hlW -- "$executable"); then
    echo "Could not read ELF headers from staged executable: $executable" >&2
    exit 1
fi
if ! grep -Eq '^[[:blank:]]*Class:[[:blank:]]+ELF64$' <<< "$elf_headers" ||
    ! grep -Eq '^[[:blank:]]*Machine:.*[Xx]86-64$' <<< "$elf_headers"; then
    echo "Expected a 64-bit x86-64 ELF executable: $executable" >&2
    exit 1
fi
if [[ $elf_headers != *'[Requesting program interpreter: /lib/ld-musl-x86_64.so.1]'* ]]; then
    echo "Expected a dynamically linked musl executable with interpreter /lib/ld-musl-x86_64.so.1: $executable" >&2
    exit 1
fi
sh "$recipe_dir/../verify-icon.sh" "$stage/usr/share"
mkdir -p -- "$output"
archive="$name-$version-r0.apk"
[[ ! -e $output/$archive && ! -L $output/$archive ]] || {
    echo "Output already exists: $output/$archive" >&2; exit 1;
}
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/stage"
cp -R -- "$stage/usr" "$scratch/stage/"
chown -R 0:0 "$scratch/stage"
find "$scratch/stage" -type d -exec chmod 755 {} +
find "$scratch/stage" -type f -exec chmod 644 {} +
chmod 755 "$scratch/stage/usr/bin/$name"

apk mkpkg --info "name:$name" --info "version:$version-r0" --info 'arch:x86_64' \
    --info 'description:Native desktop MQTT client for local evaluation' \
    --info 'url:https://github.com/HanHan666666/MQTT-Explorer-Rust' \
    --info 'license:CC-BY-ND-4.0' \
    --info 'depends:musl libgcc alsa-lib fontconfig freetype libxkbcommon libxkbcommon-x11 libxcb libx11 wayland-libs-client libssl3 libcrypto3 vulkan-loader dbus-libs ca-certificates hicolor-icon-theme' \
    --files "$scratch/stage" --output "$scratch/$archive"
(set -C; cat -- "$scratch/$archive" > "$output/$archive")
printf '%s\n' "$output/$archive"
