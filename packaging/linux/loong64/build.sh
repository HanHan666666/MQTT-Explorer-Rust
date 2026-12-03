#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 || $(dpkg --print-architecture) != amd64 ]]; then
    echo 'Usage: build.sh NEW_EXECUTABLE VERSION (inside the amd64 LoongArch64 build image)' >&2
    exit 2
fi
output=$(realpath -m -- "$1")
version=$2
if [[ -e "$output" || -L "$output" ]]; then
    echo "Output already exists: $output" >&2
    exit 1
fi
linux_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
source "$linux_dir/architecture.sh"
cd -- "$linux_dir/../.."

export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends build-essential bison ca-certificates curl cmake \
    meson ninja-build pkgconf python3 qemu-user xz-utils

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
target=loongarch64-unknown-linux-gnu
libc_sysroot=$($target-gcc -print-sysroot)
loader="$libc_sysroot/lib64/ld-linux-loongarch-lp64d.so.1"
native_sysroot=$scratch/native
mkdir -p "$scratch/sources" "$native_sysroot"
(
    cd -- "$scratch/sources"
    bash "$linux_dir/loong64/build-libraries.sh" "$native_sysroot"
)

export CARGO_HOME=${CARGO_HOME:-$scratch/cargo}
export RUSTUP_HOME=${RUSTUP_HOME:-$scratch/rustup}
export PATH="$CARGO_HOME/bin:$PATH"
curl -fLsS --retry 3 -o "$scratch/rustup-init" \
    https://static.rust-lang.org/rustup/archive/1.29.0/x86_64-unknown-linux-gnu/rustup-init
printf '%s  %s\n' 4acc9acc76d5079515b46346a485974457b5a79893cfb01112423c89aeb5aa10 "$scratch/rustup-init" | sha256sum --check
chmod 755 "$scratch/rustup-init"
"$scratch/rustup-init" -y --profile minimal --default-toolchain none --no-modify-path
rustup set auto-self-update disable
rustup target add "$target"

for compiler in gcc g++; do
    wrapper="$scratch/$compiler"
    printf '#!/bin/sh\nexec %s-%s -I"%s/usr/include" -L"%s/usr/lib" -Wl,-rpath-link,"%s/usr/lib" "$@"\n' \
        "$target" "$compiler" "$native_sysroot" "$native_sysroot" "$native_sysroot" > "$wrapper"
    chmod 755 "$wrapper"
done

export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$scratch/target}
export CARGO_TARGET_LOONGARCH64_UNKNOWN_LINUX_GNU_LINKER="$scratch/gcc"
export CC_loongarch64_unknown_linux_gnu="$scratch/gcc"
export CXX_loongarch64_unknown_linux_gnu="$scratch/g++"
export AR_loongarch64_unknown_linux_gnu="$target-ar"
export PKG_CONFIG_SYSROOT_DIR_loongarch64_unknown_linux_gnu="$native_sysroot"
export PKG_CONFIG_LIBDIR_loongarch64_unknown_linux_gnu="$native_sysroot/usr/lib/pkgconfig:$native_sysroot/usr/share/pkgconfig"
export PKG_CONFIG_PATH_loongarch64_unknown_linux_gnu=''
export RUST_FONTCONFIG_DLOPEN=1
cargo build --locked --release -p mqtt-explorer-rust -p mqtt-explorer-cli --target "$target" --jobs "${CARGO_BUILD_JOBS:-4}"

executable="$CARGO_TARGET_DIR/$target/release/mqtt-explorer-rust"
linux_validate_elf "$executable" gnu loong64
linux_check_glibc_max "$executable" 2.36
for library in "$native_sysroot"/usr/lib/*.so.*.*; do
    if [[ ! -L $library ]]; then linux_check_glibc_max "$library" 2.36; fi
done
gcc_runtime=$(dirname -- "$($target-gcc -print-file-name=libgcc_s.so.1)")
runtime_path="$native_sysroot/usr/lib:$libc_sysroot/lib64:$libc_sysroot/usr/lib64:$gcc_runtime"
qemu=(qemu-loongarch64 -L "$libc_sysroot" -E LD_BIND_NOW=1 "$loader" --inhibit-cache --library-path "$runtime_path")
"${qemu[@]}" --version | grep -F '2.36'
timeout 15 "${qemu[@]}" "$executable" --version | grep -Fx "MQTT Explorer Rust $version"
install -m755 -- "$executable" "$output"
cli="$CARGO_TARGET_DIR/$target/release/mqtt-explorer-cli"
linux_check_glibc_max "$cli" 2.36
timeout 15 "${qemu[@]}" "$cli" --version | grep -Fx "mqtt-explorer-cli $version"
install -m755 -- "$cli" "$(dirname -- "$output")/mqtt-explorer-cli"
