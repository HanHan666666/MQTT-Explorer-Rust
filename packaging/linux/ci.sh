#!/usr/bin/env bash
set -euo pipefail

source_dir=/source/packaging/linux
stage=/output/linux-stage
out=/output/linux
version=${PACKAGE_VERSION:?Set PACKAGE_VERSION from package metadata}
arch=${2:-x86_64}
app=mqtt-explorer-rust
source "$source_dir/architecture.sh"
deb_arch=$(linux_deb_arch "$arch")
tar_arch=$(linux_tar_arch "$arch")

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
cd -- "$scratch"

package() {
    bash "$source_dir/package.sh" "$1" "$stage" "$version" "$out" "$arch"
}

check_version() {
    "$@" --version | grep -Fx "MQTT Explorer Rust $version"
}

check_icon() {
    sh "$source_dir/verify-icon.sh" "$1"
}

make_deb_and_tar() {
    desktop-file-validate "$stage"/usr/share/applications/*.desktop
    package deb
    package tar
    deb=$out/${app}_${version}_$deb_arch.deb
    [[ $(dpkg-deb --field "$deb" Architecture) == "$deb_arch" ]]
    [[ $(dpkg-deb --field "$deb" Version) == "$version" ]]
    dpkg-deb --extract "$deb" deb-files
    mkdir tar-files
    tar -xzf "$out/$app-$version-linux-$tar_arch.tar.gz" -C tar-files --strip-components=1
    diff -r "$stage/usr" deb-files/usr
    diff -r "$stage/usr" tar-files/usr
    check_icon deb-files/usr/share
    check_icon tar-files/usr/share
}

case "${1:-}" in
    debian)
        [[ $(dpkg --print-architecture) == "$deb_arch" && $arch != loong64 ]]
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -qq
        apt-get install -y --no-install-recommends autoconf automake binutils \
            build-essential ca-certificates clang curl desktop-file-utils file libfuse3-dev libtool libzstd-dev \
            pkg-config squashfs-tools zlib1g-dev
        make_deb_and_tar
        apt-get install -y --no-install-recommends "$deb"
        cmp "$stage/usr/bin/$app" "/usr/bin/$app"
        check_icon /usr/share
        check_version "/usr/bin/$app"
        check_version "tar-files/usr/bin/$app"

        mkdir appimage-tools
        bash "$source_dir/appimage/tools.sh" appimage-tools "$arch"
        APPIMAGETOOL=$PWD/appimage-tools/appimagetool APPIMAGE_RUNTIME=$PWD/appimage-tools/runtime-$arch package appimage
        appimage=$out/$app-$version-linux-$arch.AppImage
        linux_validate_elf "$appimage" gnu "$arch"
        "$appimage" --appimage-extract > /dev/null
        cmp "$stage/usr/bin/$app" "squashfs-root/usr/bin/$app"
        check_icon squashfs-root/usr/share
        app_id=io.github.hanhan666666.MQTTExplorerRust
        cmp "squashfs-root/$app_id.desktop" "squashfs-root/usr/share/applications/$app_id.desktop"
        cmp "squashfs-root/$app_id.png" "squashfs-root/usr/share/icons/hicolor/256x256/apps/$app_id.png"
        cmp "squashfs-root/.DirIcon" "squashfs-root/$app_id.png"
        cmp "appimage-tools/runtime-$arch.notices" "squashfs-root/usr/share/doc/$app/APPIMAGE-RUNTIME-NOTICES"
        check_version "$appimage" --appimage-extract-and-run

        if [[ $arch == x86_64 ]]; then
            apt-get install -y --no-install-recommends dbus-x11 fonts-dejavu-core mesa-vulkan-drivers xauth xvfb
            sh "$source_dir/verify-startup.sh" "/usr/bin/$app"
            sh "$source_dir/verify-startup.sh" "tar-files/usr/bin/$app"
            APPIMAGE_EXTRACT_AND_RUN=1 sh "$source_dir/verify-startup.sh" "$appimage"
        fi
        ;;
    fedora)
        [[ $(uname -m) == "$arch" && $arch != loong64 ]]
        dnf -y install rpm-build binutils diffutils
        package rpm
        rpm=$out/$app-$version-1.$arch.rpm
        [[ $(rpm -qp --queryformat '%{ARCH} %{VERSION} %{RELEASE}' "$rpm") == "$arch $version 1" ]]
        dnf -y install "$rpm"
        linux_validate_elf "/usr/bin/$app" gnu "$arch"
        check_icon /usr/share
        check_version "/usr/bin/$app"
        if [[ $arch == x86_64 ]]; then
            dnf -y install dbus-daemon mesa-vulkan-drivers xorg-x11-server-Xvfb xorg-x11-xauth
            sh "$source_dir/verify-startup.sh" "/usr/bin/$app"
        fi
        ;;
    loong64)
        [[ $arch == loong64 ]]
        export DEBIAN_FRONTEND=noninteractive
        dpkg --add-architecture loong64
        printf 'path-exclude=/usr/share/doc/*\n' > /etc/dpkg/dpkg.cfg.d/99-cross-no-docs
        apt-get update -qq
        apt-get install -y --no-install-recommends binutils desktop-file-utils qemu-user
        make_deb_and_tar
        apt-get install -y --no-install-recommends "$deb"
        cmp "$stage/usr/bin/$app" "/usr/bin/$app"
        check_icon /usr/share
        check_version qemu-loongarch64 "/usr/bin/$app"
        check_version qemu-loongarch64 "tar-files/usr/bin/$app"
        ;;
    arch)
        bash "$source_dir/arch/package.sh" "$stage" "$version" "$out"
        pacman --noconfirm -Syu --needed xorg-server-xvfb xorg-xauth ttf-dejavu vulkan-swrast
        pacman --noconfirm -U "$out/$app-$version-1-x86_64.pkg.tar.zst"
        cmp "$stage/usr/bin/$app" "/usr/bin/$app"
        check_icon /usr/share
        sh "$source_dir/verify-startup.sh" "/usr/bin/$app"
        ;;
    flatpak)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -qq
        apt-get install -y --no-install-recommends binutils ca-certificates dbus dbus-x11 \
            flatpak x11-utils xauth xdg-dbus-proxy xvfb
        bash "$source_dir/flatpak/package.sh" "$stage" "$version" "$out"
        bash "$source_dir/flatpak/verify.sh" "$out/$app-$version-linux-x86_64.flatpak"
        ;;
    *) echo 'Usage: ci.sh {debian|fedora|loong64|arch|flatpak} [x86_64|aarch64|loong64] (in a CI container)' >&2; exit 2 ;;
esac
