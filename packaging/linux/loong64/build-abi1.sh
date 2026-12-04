#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 || $(uname -sm) != 'Linux x86_64' ]]; then
    echo 'Usage: build-abi1.sh NEW_OUTPUT_DIRECTORY (Linux x86-64 with the workspace Cargo)' >&2
    exit 2
fi
out=$(realpath -m -- "$1")
if [[ -e $out || -L $out || ! -d $(dirname -- "$out") ]]; then
    echo 'Pass a new output directory whose parent already exists.' >&2
    exit 2
fi
if [[ -n ${LOONGARCH_SOURCE_CACHE:-} ]]; then
    export LOONGARCH_SOURCE_CACHE=$(realpath -e -- "$LOONGARCH_SOURCE_CACHE")
fi
linux_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
source "$linux_dir/architecture.sh"
cd -- "$linux_dir/../.."
cargo_bin=$(command -v cargo)
cargo_version=$("$cargo_bin" --version)
if [[ $cargo_version != 'cargo 1.98.1 '* ]]; then
    echo "Use the workspace Cargo 1.98.1 (found $cargo_version)." >&2
    exit 2
fi

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
target=loongarch64-unknown-linux-gnu
rust_mirror=https://rust-lang.loongnix.cn/dist/1.99.0/2026-10-09
gcc_archive=x86_64-linux-gnu-cross-tools-loongarch64-unknown-linux-gnu-oldworld.tar.xz
gcc_release=https://github.com/loong64/cross-tools/releases/download/canadian-20250803
mkdir -p "$scratch"/{downloads,toolchain,rust,native,sources}

fetch() {
    local url=$1 digest=$2 archive="$scratch/downloads/${1##*/}"
    if [[ -n ${LOONGARCH_SOURCE_CACHE:-} && -f $LOONGARCH_SOURCE_CACHE/${archive##*/} ]]; then
        cp -- "$LOONGARCH_SOURCE_CACHE/${archive##*/}" "$archive"
    else
        curl -fLsS --retry 3 --retry-all-errors -o "$archive" "$url"
    fi
    printf '%s  %s\n' "$digest" "$archive" | sha256sum --check
}

install_rust_component() {
    local component=$1 digest=$2
    fetch "$rust_mirror/$component.tar.xz" "$digest"
    tar -xJf "$scratch/downloads/$component.tar.xz" -C "$scratch/downloads"
    bash "$scratch/downloads/$component/install.sh" --prefix="$scratch/rust" --disable-ldconfig
}

fetch "$gcc_release/$gcc_archive" 4aa49ed1164c92ed347af8d3e2f9f870ee5298b9417e9314353f0f41fa2a0309
tar -xJf "$scratch/downloads/$gcc_archive" -C "$scratch/toolchain" --strip-components=1
install_rust_component rustc-1.99.0-x86_64-unknown-linux-gnu 6b284c70b8cc3e8514bf6ebd228742a7e9fcdcdc44899e9983f1ec8de2ae78bb
install_rust_component rust-std-1.99.0-x86_64-unknown-linux-gnu daedb875f51529e0901959cfc54ea47ab6e98f919fa7e01c6ff25277d0c23c54
install_rust_component rust-std-1.99.0-loongarch64-unknown-linux-gnu d08d6c7bec1678d6e3a9fa3f0f8bfffb748142c910282be82f9bd888b9ade820

export PATH="$scratch/toolchain/bin:$PATH"
native_sysroot=$scratch/native
(
    cd -- "$scratch/sources"
    bash "$linux_dir/loong64/build-libraries.sh" "$native_sysroot"
)

for compiler in gcc g++; do
    printf '#!/bin/sh\nexec %s-%s -I"%s/usr/include" -L"%s/usr/lib" -Wl,-rpath-link,"%s/usr/lib" "$@"\n' \
        "$target" "$compiler" "$native_sysroot" "$native_sysroot" "$native_sysroot" > "$scratch/$compiler"
    chmod 755 "$scratch/$compiler"
done

export RUSTC="$scratch/rust/bin/rustc"
export CARGO_TARGET_DIR="$scratch/target"
export CARGO_TARGET_LOONGARCH64_UNKNOWN_LINUX_GNU_LINKER="$scratch/gcc"
export CC_loongarch64_unknown_linux_gnu="$scratch/gcc"
export CXX_loongarch64_unknown_linux_gnu="$scratch/g++"
export AR_loongarch64_unknown_linux_gnu="$target-ar"
export PKG_CONFIG_SYSROOT_DIR_loongarch64_unknown_linux_gnu="$native_sysroot"
export PKG_CONFIG_LIBDIR_loongarch64_unknown_linux_gnu="$native_sysroot/usr/lib/pkgconfig:$native_sysroot/usr/share/pkgconfig"
export PKG_CONFIG_PATH_loongarch64_unknown_linux_gnu=''
export RUST_FONTCONFIG_DLOPEN=1
"$cargo_bin" build --locked --release -p mqtt-explorer-rust -p mqtt-explorer-cli --target "$target" --jobs "${CARGO_BUILD_JOBS:-4}"

release_dir=$CARGO_TARGET_DIR/$target/release
for binary in mqtt-explorer-rust mqtt-explorer-cli; do
    linux_validate_elf "$release_dir/$binary" gnu loongarch64
    linux_check_glibc_max "$release_dir/$binary" 2.28
done
version=$(bash "$linux_dir/../version.sh")
mkdir -- "$out"
bash "$linux_dir/stage.sh" "$release_dir/mqtt-explorer-rust" "$scratch/stage" gnu loongarch64
bash "$linux_dir/package.sh" deb "$scratch/stage" "$version" "$out" loongarch64
bash "$linux_dir/package.sh" tar "$scratch/stage" "$version" "$out" loongarch64
