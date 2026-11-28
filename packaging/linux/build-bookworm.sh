#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 ]]; then
    echo 'Usage: build-bookworm.sh NEW_EXECUTABLE (inside rust:1.98.1-bookworm)' >&2
    exit 2
fi

output=$(realpath -m -- "$1")
if [[ -e "$output" || -L "$output" ]]; then
    echo "Output already exists: $output" >&2
    exit 1
fi
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."

apt-get update
apt-get install -y --no-install-recommends \
    ca-certificates cmake pkg-config libasound2-dev libfontconfig1-dev libfreetype-dev \
    libxkbcommon-x11-dev libwayland-dev libxcb-shape0-dev libxcb-xfixes0-dev libx11-xcb-dev \
    libssl-dev libclang-dev libvulkan-dev libdbus-1-dev

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$scratch/target}
cargo build --locked --release -p desktop --jobs "${CARGO_BUILD_JOBS:-4}"
install -m755 "$CARGO_TARGET_DIR/release/desktop" "$output"
