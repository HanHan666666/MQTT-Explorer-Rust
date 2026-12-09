#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C SOURCE_DATE_EPOCH=0

assets=${1:?Usage: prepare-debs.sh VERIFIED_RELEASE_ASSETS NEW_OUTPUT_DIRECTORY APPROVED_ICON_PNG}
out=$(realpath -m -- "${2:?Pass a new output directory}")
icon=${3:?Pass the verified store icon PNG}
workspace=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
tag=${RELEASE_TAG:?Set RELEASE_TAG to the verified release tag}
[[ $tag =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || exit 2
version=${tag#v}
store_version=$version.0
app=mqtt-explorer-rust
desktop_id=io.github.hanhan666666.MQTTExplorerRust
store_id=io.github.hanhan666666.mqttexplorerrust.native
source "$workspace/packaging/linux/architecture.sh"

mkdir -- "$out"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
sh "$workspace/packaging/extract-icon.sh" > "$work/expected-icon.png"
cmp -s "$work/expected-icon.png" "$icon" || { echo 'The UOS repack icon does not match app.ico.' >&2; exit 1; }

for arch in amd64 arm64 loong64; do
    case "$arch" in
        amd64) elf_arch=x86_64 ;;
        arm64) elf_arch=aarch64 ;;
        loong64) elf_arch=loong64 ;;
    esac
    name=${app}_${version}_${arch}.deb
    original=$assets/$name
    if [[ $(dpkg-deb -f "$original" Package) != "$app" ||
          $(dpkg-deb -f "$original" Version) != "$version" ||
          $(dpkg-deb -f "$original" Architecture) != "$arch" ]]; then
        printf 'Unexpected native DEB metadata: %s\n' "$name" >&2
        exit 1
    fi
    runtime=$(linux_deb_runtime "$elf_arch")
    depends=$(dpkg-deb -f "$original" Depends)
    if [[ $depends != "$runtime, "* ]]; then
        printf 'Unexpected DEB runtime dependencies in %s: %s\nExpected: %s\n' "$name" "$depends" "$runtime" >&2
        exit 1
    fi

    input=$work/input-$arch
    root=$work/deb-$arch
    prefix=/opt/apps/$store_id
    payload=$root$prefix
    dpkg-deb -x "$original" "$input"
    linux_check_deb_runtime "$elf_arch" "$input/usr/bin/$app" "$input/usr/bin/mqtt-explorer-cli"
    mkdir -p "$root/DEBIAN" "$payload/entries/applications"
    dpkg-deb -f "$original" | sed -e "s|^Package: $app$|Package: $store_id|" \
        -e "s|^Version: $version$|Version: $store_version|" > "$root/DEBIAN/control"
    install -Dm755 "$input/usr/bin/$app" "$payload/files/bin/$app"
    install -Dm755 "$input/usr/bin/mqtt-explorer-cli" "$payload/files/bin/mqtt-explorer-cli"
    install -Dm644 "$input/usr/share/doc/$app/SKILL.md" "$payload/files/share/doc/$app/SKILL.md"
    install -Dm644 "$icon" "$payload/entries/icons/hicolor/256x256/apps/$store_id.png"
    for doc in LICENSE THIRD-PARTY-NOTICES USER-GUIDE.md EVALUATION.md; do
        install -Dm644 "$input/usr/share/doc/$app/$doc" "$payload/files/share/doc/$app/$doc"
    done
    install -m644 "$workspace/apps/desktop/resources/ICON-NOTICE.txt" "$payload/files/share/doc/$app/ICON-NOTICE.txt"
    entry=$payload/entries/applications/$store_id.desktop
    sed -e "s|^Exec=$app$|Exec=$prefix/files/bin/$app|" -e "s|^Icon=.*|Icon=$store_id|" \
        "$input/usr/share/applications/$desktop_id.desktop" > "$entry"
    printf 'StartupNotify=true\n' >> "$entry"
    grep -Fxq "Exec=$prefix/files/bin/$app" "$entry"
    printf '{"appid":"%s","name":"MQTT Explorer Rust","version":"%s","arch":["%s"],"permissions":{"clipboard":true}}\n' \
        "$store_id" "$store_version" "$arch" > "$payload/info"
    artifact="$work/${store_id}_${store_version}_${arch}.deb"
    dpkg-deb --build --root-owner-group --threads-max=1 -Zxz -z6 "$root" "$artifact"
    dpkg-deb -x "$artifact" "$work/check-$arch"
    sh "$workspace/packaging/linux/verify-icon.sh" "$work/check-$arch$prefix/entries" "$store_id"
    mv -- "$artifact" "$out/"
done
