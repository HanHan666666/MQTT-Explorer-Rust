#!/usr/bin/env bash
set -euo pipefail
umask 022

die() {
  printf 'Arch package: %s\n' "$1" >&2
  exit 1
}

[[ $# == 3 ]] || die 'usage: package.sh STAGE VERSION OUTPUT_DIRECTORY'
stage=$1
version=$2
output=$3
name=mqtt-explorer-rust

[[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || die 'VERSION must be MAJOR.MINOR.PATCH'
[[ -f "$stage/usr/bin/$name" && -x "$stage/usr/bin/$name" ]] || die "missing staged executable: $stage/usr/bin/$name"
[[ $(uname -m) == x86_64 ]] || die 'requires an x86_64 Arch Linux packager'
command -v makepkg >/dev/null || die 'makepkg is required (use archlinux:base-devel)'

recipe_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
sh "$recipe_dir/../verify-icon.sh" "$stage/usr/share"
archive="$name-$version-1-x86_64.pkg.tar.zst"
destination="$output/$archive"
mkdir -p -- "$output"
[[ ! -e "$destination" && ! -L "$destination" ]] || die "output already exists: $destination"

work=$(mktemp -d /tmp/mqtt-explorer-rust-arch.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
cp -- "$recipe_dir/PKGBUILD" "$work/"
cp -R -- "$stage/usr" "$work/"

builder=()
if (( EUID == 0 )); then
  chown -R nobody: -- "$work"
  builder=(runuser -u nobody --)
fi
(
  cd -- "$work"
  "${builder[@]}" env HOME="$work" XDG_CONFIG_HOME="$work" PKGDEST="$work" \
    MQTT_EXPLORER_RUST_PKGVER="$version" makepkg --nodeps --nosign
)

(set -C; cat -- "$work/$archive" > "$destination")
printf '%s\n' "$destination"
