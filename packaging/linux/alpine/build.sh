#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 ]]; then
    echo 'Usage: build.sh OUTPUT_DIRECTORY (inside rust:1.98.1-alpine3.23)' >&2
    exit 2
fi

linux_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
workspace=$(cd -- "$linux_dir/../.." && pwd)
[[ $(uname -m) == x86_64 && -f /etc/alpine-release ]] || {
    echo 'An x86_64 Alpine build environment is required.' >&2
    exit 1
}

apk add --no-cache bash coreutils binutils build-base cmake clang clang-libclang pkgconf linux-headers \
    alsa-lib-dev fontconfig-dev freetype-dev libxkbcommon-dev wayland-dev libxcb-dev \
    libx11-dev openssl-dev vulkan-loader-dev dbus-dev jq

output=$(realpath -e -- "$1")
[[ -d $output ]] || { echo "Not an output directory: $output" >&2; exit 2; }
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$scratch/target}
export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C target-feature=-crt-static"
cd -- "$workspace"
cargo build --locked --release -p mqtt-explorer-rust -p mqtt-explorer-cli --target x86_64-unknown-linux-musl --jobs "${CARGO_BUILD_JOBS:-5}"
version=$(bash "$workspace/packaging/version.sh")
bash "$linux_dir/stage.sh" "$CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release/mqtt-explorer-rust" "$scratch/stage" musl
bash "$linux_dir/alpine/package.sh" "$scratch/stage" "$version" "$output"
