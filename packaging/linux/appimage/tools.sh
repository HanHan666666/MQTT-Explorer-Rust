#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 || ! -d "$1" ]]; then
    echo 'Usage: tools.sh EXISTING_DIRECTORY [x86_64|aarch64] (inside Debian Bookworm)' >&2
    exit 2
fi
out=$(realpath -e -- "$1")
arch=${2:-x86_64}
linux_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
source "$linux_dir/architecture.sh"
case "$arch" in
    x86_64) tool_sha=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 ;;
    aarch64) tool_sha=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158 ;;
    *) echo "Unsupported AppImage architecture: $arch" >&2; exit 2 ;;
esac
runtime_commit=dd6cebedcbddde9c82f89b011e8e1d40b6e43868
runtime_url=https://codeload.github.com/AppImage/type2-runtime/tar.gz/$runtime_commit
squashfuse_url=https://codeload.github.com/vasi/squashfuse/tar.gz/refs/tags/0.5.2

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
cd -- "$scratch"
curl -fLsS --retry 3 -o appimagetool \
    "https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-$arch.AppImage"
curl -fLsS --retry 3 -o type2-runtime.tar.gz "$runtime_url"
curl -fLsS --retry 3 -o squashfuse.tar.gz "$squashfuse_url"
printf '%s  appimagetool\n' "$tool_sha" | sha256sum --check
sha256sum --check <<'EOF'
f5fec23be76e50e2445ed2d018bac49b367490fc483c62c4637e99ec705d27ba  type2-runtime.tar.gz
db0238c5981dabbd80ee09ae15387f390091668ca060a7bc38047912491443d3  squashfuse.tar.gz
EOF
tar -xzf type2-runtime.tar.gz
tar -xzf squashfuse.tar.gz
runtime_src=$scratch/type2-runtime-$runtime_commit
squashfuse_src=$scratch/squashfuse-0.5.2
prefix=$scratch/prefix
(
    cd -- "$squashfuse_src"
    ./autogen.sh
    CFLAGS='-Os -ffunction-sections -fdata-sections -fPIC' ./configure --prefix="$prefix" \
        --disable-shared --enable-static --disable-high-level --disable-demo
    make -j4
    make install
    install -m644 ./*.h "$prefix/include/squashfuse/"
)

sed '/^  \.static : ALIGN(0x404) {$/,/^  }$/d' "$runtime_src/src/runtime/data_sections.ld" > data_sections.ld
read -r -a fuse_cflags <<< "$(pkg-config --cflags fuse3)"
read -r -a fuse_libs <<< "$(pkg-config --libs fuse3)"
clang -std=gnu99 -Os -D_FILE_OFFSET_BITS=64 "-DGIT_COMMIT=\"https://github.com/AppImage/type2-runtime/commit/$runtime_commit\"" \
    -ffunction-sections -fdata-sections -Wall -Werror -fPIE -pie -T data_sections.ld -Wl,--gc-sections \
    -I"$prefix/include" -I"$prefix/include/squashfuse" "${fuse_cflags[@]}" "$runtime_src/src/runtime/runtime.c" \
    -Wl,--start-group "$prefix/lib/libsquashfuse.a" "$prefix/lib/libsquashfuse_ll.a" -Wl,--end-group \
    "${fuse_libs[@]}" -lzstd -lz -pthread -o runtime
strip --strip-unneeded runtime
printf 'AI\002' | dd of=runtime bs=1 count=3 seek=8 conv=notrunc status=none
linux_validate_elf runtime gnu "$arch"
links=$(LC_ALL=C readelf -dW runtime)
sections=$(LC_ALL=C readelf -SW runtime)
if [[ $links != *'[libfuse3.so.3]'* || $links == *'(RPATH)'* || $links == *'(RUNPATH)'* || $sections == *' .static '* ]]; then
    echo 'AppImage runtime must use the system FUSE 3 shared library and have no static marker.' >&2
    exit 1
fi

{
    cat <<EOF
MQTT Explorer Rust AppImage runtime notices

This runtime is built from the following upstream sources:
  $runtime_url
  $squashfuse_url

The build links squashfuse statically, and uses the host's shared libfuse3,
zstd, zlib and libc. Those shared libraries are not shipped in this AppImage.
The upstream runtime license below also describes the upstream static build;
its list of static libraries does not apply to this build.

AppImage type2-runtime ($runtime_commit):
EOF
    cat "$runtime_src/LICENSE"
    printf '\n\nsquashfuse 0.5.2:\n\n'
    cat "$squashfuse_src/LICENSE"
} > runtime.notices
install -m755 appimagetool "$out/appimagetool"
install -m755 runtime "$out/runtime-$arch"
install -m644 runtime.notices "$out/runtime-$arch.notices"
