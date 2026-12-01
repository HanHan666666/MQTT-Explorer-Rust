#!/bin/sh
set -eu
umask 022

die() {
    printf 'Slackware package: %s\n' "$1" >&2
    exit 1
}

[ "$#" -eq 3 ] || die 'usage: package.sh STAGE VERSION OUTPUT_DIRECTORY'
stage=$1
version=$2
output=$3
name=mqtt-explorer-rust

expr "v$version" : 'v[0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*$' >/dev/null || die 'VERSION must be MAJOR.MINOR.PATCH'
[ -x "$stage/usr/bin/$name" ] || die "missing staged executable: $stage/usr/bin/$name"
for tool in makepkg readelf xz; do
    command -v "$tool" >/dev/null || die "$tool is required on the Slackware packaging host"
done
export LC_ALL=C
readelf -h "$stage/usr/bin/$name" | grep -Eq 'Machine:.*(X86-64|x86-64)' || die 'expected an x86_64 executable'
readelf -lW "$stage/usr/bin/$name" | grep -Fq '[Requesting program interpreter: /lib64/ld-linux-x86-64.so.2]' || die 'expected a glibc executable'
recipe_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
sh "$recipe_dir/../verify-icon.sh" "$stage/usr/share"

mkdir -p "$output"
output=$(cd "$output" && pwd -P)
archive="$name-$version-x86_64-1.txz"
[ ! -e "$output/$archive" ] && [ ! -L "$output/$archive" ] || die "output already exists: $output/$archive"

work=$(mktemp -d "${TMPDIR:-/tmp}/mqtt-explorer-rust-slackware.XXXXXXXX")
trap 'rm -rf "$work"' 0
mkdir -p "$work/stage/install"
cp -R "$stage/usr" "$work/stage/"
cat > "$work/stage/install/slack-desc" <<'EOF'
mqtt-explorer-rust: MQTT Explorer Rust
mqtt-explorer-rust:
mqtt-explorer-rust: Native desktop MQTT client for local evaluation.
mqtt-explorer-rust: Browse topics, inspect payloads and read message history.
mqtt-explorer-rust:
mqtt-explorer-rust: https://github.com/HanHan666666/MQTT-Explorer-Rust
mqtt-explorer-rust:
mqtt-explorer-rust:
mqtt-explorer-rust:
mqtt-explorer-rust:
mqtt-explorer-rust:
EOF
(
    cd "$work/stage"
    makepkg -l y -c n "$work/$archive"
)
(set -C; cat "$work/$archive" > "$output/$archive")
printf '%s\n' "$output/$archive"
