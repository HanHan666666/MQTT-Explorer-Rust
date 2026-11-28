#!/usr/bin/env bash
set -euo pipefail
umask 022

die() {
  printf 'Linyaps package: %s\n' "$1" >&2
  exit 1
}

[[ $# == 3 ]] || die 'usage: package.sh STAGE VERSION OUTPUT_DIRECTORY'
stage=$1
version=$2
output=$3
name=mqtt-explorer-next

[[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || die 'VERSION must be MAJOR.MINOR.PATCH'
[[ -f "$stage/usr/bin/$name" && -x "$stage/usr/bin/$name" ]] || die "missing staged executable: $stage/usr/bin/$name"
[[ $(uname -m) == x86_64 ]] || die 'requires an x86_64 Linyaps host'
command -v ll-builder >/dev/null || die 'll-builder is required (use Linyaps 1.14)'

recipe_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
archive="$name-$version-x86_64.uab"
destination="$output/$archive"
mkdir -p -- "$output"
[[ ! -e "$destination" && ! -L "$destination" ]] || die "output already exists: $destination"

work=$(mktemp -d "${TMPDIR:-/tmp}/mqtt-explorer-next-linyaps.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir -- "$work/stage"
cp -a -- "$stage/usr" "$work/stage/"
sed "s/@VERSION@/${version}.0/g" "$recipe_dir/linglong.yaml.in" > "$work/linglong.yaml"
(
  cd -- "$work"
  ll-builder build -f linglong.yaml --skip-strip-symbols
  ll-builder export -f linglong.yaml -o "$archive"
)

[[ -s "$work/$archive" ]] || die 'll-builder did not produce a UAB'
(set -C; cat -- "$work/$archive" > "$destination")
chmod 0755 -- "$destination"
printf '%s\n' "$destination"
