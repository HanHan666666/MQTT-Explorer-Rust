#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 || $(dpkg --print-architecture) != amd64 ]]; then
    echo 'Usage: build-loong64.sh NEW_EXECUTABLE (inside amd64 Debian Forky)' >&2
    exit 2
fi

output=$(realpath -m -- "$1")
if [[ -e "$output" || -L "$output" ]]; then
    echo "Output already exists: $output" >&2
    exit 1
fi
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export DEBIAN_FRONTEND=noninteractive
dpkg --add-architecture loong64
printf 'path-exclude=/usr/share/doc/*\n' > /etc/dpkg/dpkg.cfg.d/99-cross-no-docs
apt-get update
apt-get install -y --no-install-recommends \
    build-essential ca-certificates curl gcc-loongarch64-linux-gnu g++-loongarch64-linux-gnu libc6-dev-loong64-cross \
    pkgconf cmake clang libclang-dev libasound2-dev:loong64 libfontconfig-dev:loong64 libfreetype-dev:loong64 \
    libxkbcommon-x11-dev:loong64 libwayland-dev:loong64 libxcb-shape0-dev:loong64 libxcb-xfixes0-dev:loong64 \
    libx11-xcb-dev:loong64 libssl-dev:loong64 libvulkan-dev:loong64 libdbus-1-dev:loong64

export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}
export PATH="$CARGO_HOME/bin:$PATH"
curl -fLsS --retry 3 -o "$scratch/rustup-init" \
    https://static.rust-lang.org/rustup/archive/1.29.0/x86_64-unknown-linux-gnu/rustup-init
(cd -- "$scratch"; echo '4acc9acc76d5079515b46346a485974457b5a79893cfb01112423c89aeb5aa10  rustup-init' | sha256sum --check)
chmod 755 "$scratch/rustup-init"
"$scratch/rustup-init" -y --profile minimal --default-toolchain none --no-modify-path

target=loongarch64-unknown-linux-gnu
rustup target add "$target"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$scratch/target}
export CARGO_TARGET_LOONGARCH64_UNKNOWN_LINUX_GNU_LINKER=loongarch64-linux-gnu-gcc
export CC_loongarch64_unknown_linux_gnu=loongarch64-linux-gnu-gcc
export CXX_loongarch64_unknown_linux_gnu=loongarch64-linux-gnu-g++
export AR_loongarch64_unknown_linux_gnu=loongarch64-linux-gnu-ar
export PKG_CONFIG_ALLOW_CROSS=1
export PKG_CONFIG_LIBDIR=/usr/lib/loongarch64-linux-gnu/pkgconfig:/usr/share/pkgconfig
cargo build --locked --release -p desktop --target "$target" --jobs "${CARGO_BUILD_JOBS:-4}"
install -m755 "$CARGO_TARGET_DIR/$target/release/desktop" "$output"
