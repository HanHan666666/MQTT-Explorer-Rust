#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 4 ]]; then
    echo 'Usage: package.sh {tar|deb|rpm|appimage} STAGE VERSION OUTPUT_DIRECTORY' >&2
    exit 2
fi

format=$1
stage=$(realpath -e -- "$2")
version=$3
out=$(realpath -e -- "$4")
linux_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
app=mqtt-explorer-next
app_id=io.github.hanhan666666.MQTTExplorerNext
stem=$app-$version-linux-x86_64

if [[ ! "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ||
    ! -x "$stage/usr/bin/$app" || ! -d "$out" ]]; then
    echo 'Expected a MAJOR.MINOR.PATCH version, a Linux staging tree, and an existing output directory.' >&2
    exit 2
fi

case "$format" in
    tar) filename=$stem.tar.gz ;;
    deb) filename=${app}_${version}_amd64.deb ;;
    rpm) filename=$app-$version-1.x86_64.rpm ;;
    appimage) filename=$stem.AppImage ;;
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
        cat > "$work/deb/DEBIAN/control" <<EOF
Package: $app
Version: $version
Architecture: amd64
Section: net
Priority: optional
Maintainer: MQTT Explorer Next contributors
Homepage: https://github.com/HanHan666666/MQTT-Explorer-Next
Depends: libc6 (>= 2.36), libgcc-s1, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libfontconfig1, libfreetype6, libvulkan1, libwayland-client0, libdbus-1-3, ca-certificates
Recommends: fonts-dejavu-core, xdg-desktop-portal
Description: Native desktop MQTT client
 Browse MQTT topics, inspect payloads and read local message history.
EOF
        dpkg-deb --build --root-owner-group "$work/deb" "$work/$filename"
        ;;
    rpm)
        rpmbuild -bb --target x86_64 --define "_topdir $work/rpm" \
            --define "app_version $version" --define "app_stage $stage" "$linux_dir/mqtt-explorer-next.spec"
        cp -- "$work/rpm/RPMS/x86_64/$filename" "$work/$filename"
        ;;
    appimage)
        appdir=$work/appdir
        mkdir "$appdir"
        cp -a -- "$stage/usr" "$appdir/"
        ln -s -- "usr/share/applications/$app_id.desktop" "$appdir/$app_id.desktop"
        install -m644 /usr/share/icons/Adwaita/512x512/places/network-workgroup.png "$appdir/network-workgroup.png"
        install -m644 /usr/share/doc/adwaita-icon-theme/copyright \
            "$appdir/usr/share/doc/$app/ADWAITA-ICON-NOTICE"
        install -m755 "$linux_dir/appimage/AppRun" "$appdir/AppRun"
        ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "${APPIMAGETOOL:-appimagetool}" \
            --runtime-file "${APPIMAGE_RUNTIME:?Set APPIMAGE_RUNTIME to a type-2 runtime file}" \
            "$appdir" "$work/$filename"
        ;;
esac

mode=0644
if [[ "$format" == appimage ]]; then mode=0755; fi
install -m "$mode" -- "$work/$filename" "$out/$filename"
printf 'Created %s\n' "$out/$filename"
