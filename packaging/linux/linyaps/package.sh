#!/usr/bin/env bash
set -euo pipefail
umask 022

die() {
  printf 'Linyaps package: %s\n' "$1" >&2
  exit 1
}

[[ $# == 3 || $# == 4 ]] || die 'usage: package.sh STAGE VERSION OUTPUT_DIRECTORY [x86_64|arm64|loong64]'
stage=$1
version=$2
output=$3
arch=${4:-x86_64}
name=mqtt-explorer-rust
executable=$stage/usr/bin/$name
recipe_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
source "$recipe_dir/../architecture.sh"

[[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || die 'VERSION must be MAJOR.MINOR.PATCH'
[[ -f "$executable" && -x "$executable" ]] || die "missing staged executable: $executable"
case $arch in
  x86_64|loong64) elf_arch=$arch ;;
  arm64) elf_arch=aarch64 ;;
  *) die "unsupported target architecture: $arch" ;;
esac
linux_validate_elf "$executable" gnu "$elf_arch"
glibc_min=$(linux_glibc_requirement "$executable")
[[ $glibc_min =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]] || die 'could not determine ELF glibc requirement'
[[ $(printf '%s\n' 2.38 "$glibc_min" | sort -V | tail -n 1) == 2.38 ]] ||
  die "the staged ELF needs glibc $glibc_min but org.deepin.base/25.2.2 provides 2.38"

for tool in ll-builder objcopy jq dump.erofs; do
  command -v "$tool" >/dev/null || die "required tool not found: $tool"
done
host=$(uname -m)
case $host in
  aarch64) host=arm64 ;;
  loongarch64) host=loong64 ;;
esac
build_flags=(--skip-strip-symbols)
if [[ $host != "$arch" ]]; then build_flags+=(--skip-output-check); fi

archive="$name-$version-$arch.uab"
destination="$output/$archive"
mkdir -p -- "$output"
[[ ! -e "$destination" && ! -L "$destination" ]] || die "output already exists: $destination"

work=$(mktemp -d "${TMPDIR:-/tmp}/mqtt-explorer-rust-linyaps.XXXXXXXX")
cleanup() {
  if ! rm -rf -- "$work"; then
    printf 'Could not fully remove the Linyaps build directory: %s\n' "$work" >&2
  fi
}
trap cleanup EXIT
mkdir -- "$work/stage"
cp -a -- "$stage/usr" "$work/stage/"
bash "$recipe_dir/../../extract-icon.sh" > "$work/app-icon.png"
cp -- "$recipe_dir/../../../apps/desktop/resources/ICON-NOTICE.txt" "$work/ICON-NOTICE.txt"
sed -e "s/@VERSION@/${version}.0/g" -e "s/@ARCH@/$arch/g" "$recipe_dir/linglong.yaml.in" > "$work/linglong.yaml"
(
  cd -- "$work"
  ll-builder build -f linglong.yaml "${build_flags[@]}"
  ll-builder export -f linglong.yaml -o "$archive"
)

[[ -s "$work/$archive" ]] || die 'll-builder did not produce a UAB'
bash "$recipe_dir/verify.sh" "$work/$archive" "$executable" "$version" "$arch"
(set -C; cat -- "$work/$archive" > "$destination")
chmod 0755 -- "$destination"
printf '%s\n' "$destination"
