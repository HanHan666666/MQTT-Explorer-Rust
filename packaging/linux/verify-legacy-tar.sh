#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 || ! -f "$1" ]]; then
    echo 'Usage: verify-legacy-tar.sh TARBALL VERSION (inside Debian 9 or 10)' >&2
    exit 2
fi
archive=$(realpath -e -- "$1")
version=$2
source /etc/os-release
glibc=$(getconf GNU_LIBC_VERSION)
case "$ID:$VERSION_ID:$glibc" in
    'debian:9:glibc 2.24') suite=stretch ;;
    'debian:10:glibc 2.28') suite=buster ;;
    *) echo "Expected Debian 9 or 10 runtime, got $ID $VERSION_ID with $glibc" >&2; exit 2 ;;
esac
printf 'deb http://archive.debian.org/debian %s main\ndeb http://archive.debian.org/debian-security %s/updates main\n' \
    "$suite" "$suite" > /etc/apt/sources.list
export DEBIAN_FRONTEND=noninteractive
apt-get -o Acquire::Check-Valid-Until=false update
apt-get install -y --no-install-recommends libgcc1 libxcb1 libxkbcommon0 libxkbcommon-x11-0 libdbus-1-3

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
tar -xzf "$archive" -C "$scratch" --strip-components=1
printf 'Checking %s with %s (%s)\n' "${archive##*/}" "$glibc" "$suite"
LD_BIND_NOW=1 timeout 15 "$scratch/usr/bin/mqtt-explorer-rust" --version | grep -Fx "MQTT Explorer Rust $version"
LD_BIND_NOW=1 timeout 15 "$scratch/usr/bin/mqtt-explorer-cli" --version | grep -Fx "mqtt-explorer-cli $version"
test -s "$scratch/usr/share/doc/mqtt-explorer-rust/SKILL.md"
