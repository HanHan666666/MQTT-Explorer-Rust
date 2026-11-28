#!/usr/bin/env bash
set -euo pipefail

source_dir=/source/packaging/linux
stage=/output/linux-stage
out=/output/linux
evaluation=/output/linux-evaluation
version=${PACKAGE_VERSION:?Set PACKAGE_VERSION from package metadata}

case "${1:-}" in
    debian)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -qq
        apt-get install -y --no-install-recommends adwaita-icon-theme binutils ca-certificates \
            curl dbus-x11 desktop-file-utils file fonts-dejavu-core mesa-vulkan-drivers \
            squashfs-tools xauth xvfb
        desktop-file-validate "$stage"/usr/share/applications/*.desktop
        bash "$source_dir/package.sh" tar "$stage" "$version" "$out"
        bash "$source_dir/package.sh" deb "$stage" "$version" "$out"
        apt-get install -y --no-install-recommends "$out/mqtt-explorer-next_${version}_amd64.deb"
        cmp "$stage/usr/bin/mqtt-explorer-next" /usr/bin/mqtt-explorer-next
        sh "$source_dir/verify-startup.sh" /usr/bin/mqtt-explorer-next
        mkdir -p extracted appimage-tools
        tar -xzf "$out/mqtt-explorer-next-$version-linux-x86_64.tar.gz" -C extracted --strip-components=1
        cmp "$stage/usr/bin/mqtt-explorer-next" extracted/usr/bin/mqtt-explorer-next
        sh "$source_dir/verify-startup.sh" extracted/usr/bin/mqtt-explorer-next
        bash "$source_dir/appimage/tools.sh" appimage-tools
        APPIMAGETOOL=$PWD/appimage-tools/appimagetool APPIMAGE_RUNTIME=$PWD/appimage-tools/runtime-x86_64 \
            bash "$source_dir/package.sh" appimage "$stage" "$version" "$evaluation"
        APPIMAGE_EXTRACT_AND_RUN=1 sh "$source_dir/verify-startup.sh" \
            "$evaluation/mqtt-explorer-next-$version-linux-x86_64.AppImage"
        ;;
    fedora)
        dnf -y install rpm-build binutils
        bash "$source_dir/package.sh" rpm "$stage" "$version" "$out"
        dnf -y install "$out/mqtt-explorer-next-$version-1.x86_64.rpm" \
            dbus-daemon mesa-vulkan-drivers xorg-x11-server-Xvfb xorg-x11-xauth
        sh "$source_dir/verify-startup.sh" /usr/bin/mqtt-explorer-next
        ;;
    arch)
        bash "$source_dir/arch/package.sh" "$stage" "$version" "$out"
        pacman --noconfirm -Syu --needed xorg-server-xvfb xorg-xauth ttf-dejavu vulkan-swrast
        pacman --noconfirm -U "$out/mqtt-explorer-next-$version-1-x86_64.pkg.tar.zst"
        cmp "$stage/usr/bin/mqtt-explorer-next" /usr/bin/mqtt-explorer-next
        sh "$source_dir/verify-startup.sh" /usr/bin/mqtt-explorer-next
        ;;
    flatpak)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -qq
        apt-get install -y --no-install-recommends binutils ca-certificates dbus dbus-x11 \
            flatpak x11-utils xauth xdg-dbus-proxy xvfb
        bash "$source_dir/flatpak/package.sh" "$stage" "$version" "$out"
        bash "$source_dir/flatpak/verify.sh" "$out/mqtt-explorer-next-$version-linux-x86_64.flatpak"
        ;;
    *) echo 'Usage: ci.sh {debian|fedora|arch|flatpak} (inside a disposable CI container)' >&2; exit 2 ;;
esac
