#!/bin/sh
set -eu
umask 022

die() {
  printf 'Void package: %s\n' "$1" >&2
  exit 1
}

[ "$#" -eq 3 ] || die 'usage: package.sh STAGE VERSION OUTPUT_DIRECTORY'
stage=$1
version=$2
output=$3
name=mqtt-explorer-rust

case $version in
  ''|*[!0-9.]*) die 'VERSION must be MAJOR.MINOR.PATCH' ;;
esac
printf '%s\n' "$version" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' || die 'VERSION must be MAJOR.MINOR.PATCH'
[ -f "$stage/usr/bin/$name" ] && [ -x "$stage/usr/bin/$name" ] || die "missing staged executable: $stage/usr/bin/$name"
for tool in xbps-create xbps-rindex xbps-uhelper; do
  command -v "$tool" >/dev/null || die "$tool is required (use ghcr.io/void-linux/void-glibc-full)"
done
[ "$(xbps-uhelper arch)" = x86_64 ] || die 'requires a glibc x86_64 Void Linux packager'
recipe_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
sh "$recipe_dir/../verify-icon.sh" "$stage/usr/share"

pkgver="$name-${version}_1"
archive="$pkgver.x86_64.xbps"
index=x86_64-repodata
mkdir -p -- "$output"
for file in "$archive" "$index"; do
  [ ! -e "$output/$file" ] && [ ! -L "$output/$file" ] || die "output already exists: $output/$file"
done

work=$(mktemp -d /tmp/mqtt-explorer-rust-void.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
mkdir -- "$work/stage"
cp -R -- "$stage/usr" "$work/stage/"
dependencies='glibc>=2.36_1 libgcc>=0 libxcb>=0 libxkbcommon>=0 libxkbcommon-x11>=0 dbus-libs>=0 fontconfig>=0 wayland>=0 vulkan-loader>=0 ca-certificates>=0'
(
  cd -- "$work"
  xbps-create -A x86_64 -n "$pkgver" -s 'Native desktop MQTT client (local evaluation)' \
    -H 'https://github.com/HanHan666666/MQTT-Explorer-Rust' -l CC-BY-ND-4.0 \
    -D "$dependencies" stage
  xbps-rindex -a "$archive"
)

for file in "$archive" "$index"; do
  (set -C; cat -- "$work/$file" > "$output/$file")
done
printf '%s\n' "$output/$archive" "$output/$index"
