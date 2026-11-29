#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 4 || $# -gt 5 ]]; then
    echo 'Usage: package.sh {tar|deb|rpm|appimage} STAGE VERSION OUTPUT_DIRECTORY [x86_64|aarch64|loong64]' >&2
    exit 2
fi

format=$1
stage=$(realpath -e -- "$2")
version=$3
out=$(realpath -e -- "$4")
arch=${5:-x86_64}
linux_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
app=mqtt-explorer-next
app_id=io.github.hanhan666666.MQTTExplorerNext
executable=$stage/usr/bin/$app

if [[ ! "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ||
    ! -x "$executable" || ! -d "$out" ]]; then
    echo 'Expected a MAJOR.MINOR.PATCH version, a Linux staging tree, and an existing output directory.' >&2
    exit 2
fi

source "$linux_dir/architecture.sh"
linux_validate_elf "$executable" gnu "$arch"
tar_arch=$(linux_tar_arch "$arch")
stem=$app-$version-linux-$tar_arch

case "$format" in
    tar) filename=$stem.tar.gz ;;
    deb)
        deb_arch=$(linux_deb_arch "$arch")
        filename=${app}_${version}_$deb_arch.deb
        ;;
    rpm|appimage)
        if [[ $arch == loong64 ]]; then
            echo "Unsupported $format architecture: $arch" >&2
            exit 2
        fi
        if [[ $format == rpm ]]; then
            filename=$app-$version-1.$arch.rpm
        else
            filename=$app-$version-linux-$arch.AppImage
        fi
        ;;
    *) echo "Unsupported Linux package: $format" >&2; exit 2 ;;
esac
if [[ -e "$out/$filename" || -L "$out/$filename" ]]; then
    echo "Output already exists: $out/$filename" >&2
    exit 1
fi

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

case "$format" in
    tar)
        mkdir "$work/$stem"
        cp -a -- "$stage/usr" "$work/$stem/"
        tar --owner=0 --group=0 --numeric-owner -czf "$work/$filename" -C "$work" "$stem"
        ;;
    deb)
        mkdir -p "$work/deb/DEBIAN"
        cp -a -- "$stage/usr" "$work/deb/"
        glibc_min=$(linux_glibc_requirement "$executable")
        if [[ ! $glibc_min =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]]; then
            echo "Could not determine glibc requirement for $executable" >&2
            exit 1
        fi
        if dpkg --compare-versions "$glibc_min" lt 2.36; then glibc_min=2.36; fi
        cat > "$work/deb/DEBIAN/control" <<EOF
Package: $app
Version: $version
Architecture: $deb_arch
Section: net
Priority: optional
Maintainer: MQTT Explorer Next contributors
Homepage: https://github.com/HanHan666666/MQTT-Explorer-Next
Depends: libc6 (>= $glibc_min), libgcc-s1, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libfontconfig1, libfreetype6, libvulkan1, libwayland-client0, libdbus-1-3, ca-certificates
Recommends: fonts-dejavu-core, xdg-desktop-portal
Description: Native desktop MQTT client
 Browse MQTT topics, inspect payloads and read local message history.
EOF
        dpkg-deb --build --root-owner-group "$work/deb" "$work/$filename"
        ;;
    rpm)
        rpmbuild -bb --target "$arch" --define "_topdir $work/rpm" \
            --define "app_version $version" --define "app_stage $stage" "$linux_dir/mqtt-explorer-next.spec"
        cp -- "$work/rpm/RPMS/$arch/$filename" "$work/$filename"
        ;;
    appimage)
        runtime=${APPIMAGE_RUNTIME:?Set APPIMAGE_RUNTIME to a type-2 runtime file from appimage/tools.sh}
        linux_validate_elf "$runtime" gnu "$arch"
        [[ -s $runtime.notices ]] || { echo "Missing AppImage runtime notices: $runtime.notices" >&2; exit 1; }
        appdir=$work/appdir
        mkdir "$appdir"
        cp -a -- "$stage/usr" "$appdir/"
        ln -s -- "usr/share/applications/$app_id.desktop" "$appdir/$app_id.desktop"
        install -m644 /usr/share/icons/Adwaita/512x512/places/network-workgroup.png "$appdir/network-workgroup.png"
        install -m644 /usr/share/doc/adwaita-icon-theme/copyright \
            "$appdir/usr/share/doc/$app/ADWAITA-ICON-NOTICE"
        install -m644 "$runtime.notices" "$appdir/usr/share/doc/$app/APPIMAGE-RUNTIME-NOTICES"
        install -m755 "$linux_dir/appimage/AppRun" "$appdir/AppRun"
        ARCH=$arch APPIMAGE_EXTRACT_AND_RUN=1 "${APPIMAGETOOL:-appimagetool}" \
            --comp zstd --runtime-file "$runtime" \
            "$appdir" "$work/$filename"
        ;;
esac

mode=0644
if [[ "$format" == appimage ]]; then mode=0755; fi
install -m "$mode" -- "$work/$filename" "$out/$filename"
printf 'Created %s\n' "$out/$filename"
