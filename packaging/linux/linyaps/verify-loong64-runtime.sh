#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 || $(dpkg --print-architecture) != amd64 ]]; then
    echo 'Usage: verify-loong64-runtime.sh STAGE VERSION (inside amd64 Debian Forky)' >&2
    exit 2
fi
stage=$(realpath -e -- "$1")
version=$2
recipe_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
source "$recipe_dir/../architecture.sh"

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y --no-install-recommends binutils ca-certificates curl qemu-user
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
sysroot=$scratch/deepin
bash "$recipe_dir/deepin-sysroot.sh" "$sysroot" "$scratch"

libdir=$sysroot/usr/lib/loongarch64-linux-gnu
qemu=(qemu-loongarch64 -L "$sysroot" -E LD_BIND_NOW=1 "$libdir/ld-linux-loongarch-lp64d.so.1"
    --inhibit-cache --library-path "$libdir")
for binary in mqtt-explorer-rust mqtt-explorer-cli; do
    executable=$stage/usr/bin/$binary
    linux_validate_elf "$executable" gnu loong64
    linux_check_glibc_max "$executable" 2.36
    display_name=$binary
    if [[ $binary == mqtt-explorer-rust ]]; then display_name='MQTT Explorer Rust'; fi
    timeout 20 "${qemu[@]}" "$executable" --version | grep -Fx "$display_name $version"
done
