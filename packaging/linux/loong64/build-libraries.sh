#!/usr/bin/env bash
set -euo pipefail

sysroot=$1
target=loongarch64-unknown-linux-gnu
build=$(gcc -dumpmachine)
jobs=${CARGO_BUILD_JOBS:-4}
xorg=https://xorg.freedesktop.org/archive/individual

fetch() {
    local url=$1 digest=$2 archive
    archive=${url##*/}
    if [[ -n ${LOONGARCH_SOURCE_CACHE:-} && -f $LOONGARCH_SOURCE_CACHE/$archive ]]; then
        cp -- "$LOONGARCH_SOURCE_CACHE/$archive" "$archive"
    else
        curl -fLsS --retry 3 --retry-all-errors -o "$archive" "$url"
    fi
    printf '%s  %s\n' "$digest" "$archive" | sha256sum --check
    tar -xJf "$archive"
}

fetch "$xorg/proto/xorgproto-2024.1.tar.xz" 372225fd40815b8423547f5d890c5debc72e88b91088fbfb13158c20495ccb59
fetch "$xorg/proto/xcb-proto-1.17.0.tar.xz" 2c1bacd2110f4799f74de6ebb714b94cf6f80fb112316b1219480fd22562148c
fetch "$xorg/lib/libXau-1.0.12.tar.xz" 74d0e4dfa3d39ad8939e99bda37f5967aba528211076828464d2777d477fc0fb
fetch "$xorg/lib/libXdmcp-1.1.5.tar.xz" d8a5222828c3adab70adf69a5583f1d32eb5ece04304f7f8392b6a353aa2228c
fetch "$xorg/lib/libxcb-1.17.0.tar.xz" 599ebf9996710fea71622e6e184f3a8ad5b43d0e5fa8c4e407123c88a59a6d55
fetch https://xkbcommon.org/download/libxkbcommon-1.5.0.tar.xz 560f11c4bbbca10f495f3ef7d3a6aa4ca62b4f8fb0b52e7d459d18a26e46e017
fetch https://dbus.freedesktop.org/releases/dbus/dbus-1.16.2.tar.xz 0ba2a1a4b16afe7bceb2c07e9ce99a8c2c3508e5dec290dbb643384bd6beb7e2

export PKG_CONFIG_SYSROOT_DIR="$sysroot"
export PKG_CONFIG_LIBDIR="$sysroot/usr/lib/pkgconfig:$sysroot/usr/share/pkgconfig"
unset PKG_CONFIG_PATH

build_autotools() (
    cd -- "$1"
    shift
    CC="$target-gcc" PYTHON=python3 CFLAGS='-O2 -std=gnu11' CPPFLAGS="-I$sysroot/usr/include" \
        LDFLAGS="-L$sysroot/usr/lib -Wl,-rpath-link,$sysroot/usr/lib" \
        ./configure --build="$build" --host="$target" --prefix=/usr --libdir=/usr/lib "$@"
    make -j"$jobs"
    make DESTDIR="$sysroot" install
)

build_autotools xorgproto-2024.1
build_autotools xcb-proto-1.17.0
build_autotools libXau-1.0.12 --disable-static
build_autotools libXdmcp-1.1.5 --disable-static
build_autotools libxcb-1.17.0 --disable-static --disable-devel-docs

cat > cross.ini <<EOF
[binaries]
c = '$target-gcc'
cpp = '$target-g++'
ar = '$target-ar'
strip = '$target-strip'
pkg-config = '/usr/bin/pkg-config'

[host_machine]
system = 'linux'
cpu_family = 'loongarch64'
cpu = 'loongarch64'
endian = 'little'

[properties]
needs_exe_wrapper = true
sys_root = '$sysroot'
pkg_config_libdir = ['$sysroot/usr/lib/pkgconfig', '$sysroot/usr/share/pkgconfig']

[built-in options]
c_std = 'gnu11'
c_link_args = ['-Wl,-rpath-link,$sysroot/usr/lib']
EOF

build_meson() {
    local source=$1
    shift
    meson setup "$source-build" "$source" --cross-file cross.ini --prefix=/usr --libdir=lib \
        --buildtype=release --wrap-mode=nodownload "$@"
    meson compile -C "$source-build" -j "$jobs"
    DESTDIR="$sysroot" meson install -C "$source-build" --no-rebuild
}

build_meson libxkbcommon-1.5.0 -Denable-x11=true -Denable-wayland=false -Denable-tools=false \
    -Denable-docs=false -Denable-xkbregistry=false -Dxkb-config-root=/usr/share/X11/xkb
build_meson dbus-1.16.2 -Dmessage_bus=false -Dtools=false -Dmodular_tests=disabled \
    -Dinstalled_tests=false -Dsystemd=disabled -Dapparmor=disabled -Dselinux=disabled -Dlibaudit=disabled \
    -Dx11_autolaunch=disabled -Dxml_docs=disabled -Ddoxygen_docs=disabled -Dducktype_docs=disabled \
    -Dqt_help=disabled -Dtraditional_activation=false -Duser_session=false
