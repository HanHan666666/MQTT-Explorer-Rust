#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 || $(dpkg --print-architecture) != amd64 ]]; then
    echo 'Usage: build-loong64.sh NEW_EXECUTABLE [forky|deepin] (inside amd64 Debian Forky)' >&2
    exit 2
fi
profile=${2:-forky}
[[ $profile == forky || $profile == deepin ]] || { echo "Unsupported profile: $profile" >&2; exit 2; }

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
    pkgconf cmake clang libclang-dev
if [[ $profile == forky ]]; then
    apt-get install -y --no-install-recommends \
        libasound2-dev:loong64 libfontconfig-dev:loong64 libfreetype-dev:loong64 \
        libxkbcommon-x11-dev:loong64 libwayland-dev:loong64 libxcb-shape0-dev:loong64 libxcb-xfixes0-dev:loong64 \
        libx11-xcb-dev:loong64 libssl-dev:loong64 libvulkan-dev:loong64 libdbus-1-dev:loong64
else
    apt-get install -y --no-install-recommends qemu-user
    bash packaging/linux/linyaps/deepin-sysroot.sh "$scratch/deepin-sysroot" "$scratch"
fi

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
if [[ $profile == deepin ]]; then
    sysroot=$scratch/deepin-sysroot
    for compiler in gcc g++; do
        wrapper="$scratch/loong-$compiler"
        printf '#!/bin/sh\nexec loongarch64-linux-gnu-%s --sysroot="%s" -B"%s/usr/lib/loongarch64-linux-gnu" "$@"\n' \
            "$compiler" "$sysroot" "$sysroot" > "$wrapper"
        chmod 755 "$wrapper"
    done
    export CARGO_TARGET_DIR="$CARGO_TARGET_DIR/deepin-2.38"
    export CARGO_TARGET_LOONGARCH64_UNKNOWN_LINUX_GNU_LINKER="$scratch/loong-gcc"
    export CC_loongarch64_unknown_linux_gnu="$scratch/loong-gcc"
    export CXX_loongarch64_unknown_linux_gnu="$scratch/loong-g++"
    export PKG_CONFIG_SYSROOT_DIR="$sysroot"
    export PKG_CONFIG_LIBDIR="$sysroot/usr/lib/loongarch64-linux-gnu/pkgconfig:$sysroot/usr/share/pkgconfig"
fi
cargo build --locked --release -p mqtt-explorer-rust -p mqtt-explorer-cli --target "$target" --jobs "${CARGO_BUILD_JOBS:-4}"
executable="$CARGO_TARGET_DIR/$target/release/mqtt-explorer-rust"
if [[ $profile == deepin ]]; then
    versions=$(readelf --version-info "$executable" | grep -oE 'GLIBC_[0-9]+\.[0-9]+(\.[0-9]+)?' | sort -Vu)
    [[ -n $versions ]] || { echo 'No glibc version requirements found in the executable.' >&2; exit 1; }
    while read -r version; do
        if dpkg --compare-versions "${version#GLIBC_}" gt 2.38; then
            echo "Deepin base cannot satisfy $version" >&2
            exit 1
        fi
    done <<< "$versions"
    version_output=$(qemu-loongarch64 "$sysroot/usr/lib/loongarch64-linux-gnu/ld-linux-loongarch-lp64d.so.1" \
        --library-path "$sysroot/usr/lib/loongarch64-linux-gnu" "$executable" --version)
    [[ $version_output == 'MQTT Explorer Rust '* ]] || { echo "Unexpected version output: $version_output" >&2; exit 1; }
    printf '%s\n' "$version_output"
fi
install -m755 "$executable" "$output"
install -m755 "$CARGO_TARGET_DIR/$target/release/mqtt-explorer-cli" "$(dirname -- "$output")/mqtt-explorer-cli"
