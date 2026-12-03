#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 3 ]]; then
    echo 'Usage: package.sh STAGE VERSION OUTPUT_DIRECTORY' >&2
    exit 2
fi

export LC_ALL=C
app=mqtt-explorer-rust
app_id=io.github.hanhan666666.MQTTExplorerRust
arch=x86_64
runtime_branch=26.08
recipe_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
stage=$(realpath -e -- "$1")
version=$2
out=$(realpath -e -- "$3")
executable="$stage/usr/bin/$app"
desktop="$stage/usr/share/applications/$app_id.desktop"
icon="share/icons/hicolor/256x256/apps/$app_id.png"
documentation="$stage/usr/share/doc/$app"
bundle="$out/$app-$version-linux-$arch.flatpak"

if [[ ! $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ || ! -d $out ]]; then
    echo 'Expected a MAJOR.MINOR.PATCH version and an existing output directory.' >&2
    exit 2
fi
if [[ -e $bundle || -L $bundle ]]; then
    echo "Output already exists: $bundle" >&2
    exit 1
fi
if [[ ! -x $executable || ! -f $desktop || ! -d $documentation ]] ||
    ! elf_headers=$(LC_ALL=C readelf -hlW -- "$executable") ||
    ! grep -Eq '^[[:blank:]]*Machine:.*[Xx]86-64$' <<< "$elf_headers" ||
    [[ $elf_headers != *'[Requesting program interpreter: /lib64/ld-linux-x86-64.so.2]'* ]]; then
    echo 'Expected an x86-64 glibc staging tree from packaging/linux/stage.sh.' >&2
    exit 2
fi
sh "$recipe_dir/../verify-icon.sh" "$stage/usr/share"

work=$(mktemp -d -- "$out/.flatpak.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
build="$work/build"
repo="$work/repo"
artifact="$work/$app.flatpak"

install -Dm755 "$executable" "$build/files/bin/$app"
install -Dm755 "$stage/usr/bin/mqtt-explorer-cli" "$build/files/bin/mqtt-explorer-cli"
install -Dm644 "$documentation/SKILL.md" "$build/files/share/doc/$app/SKILL.md"
install -Dm644 "$desktop" "$build/files/share/applications/$app_id.desktop"
install -Dm644 "$stage/usr/$icon" "$build/files/$icon"
for name in EVALUATION.md USER-GUIDE.md ICON-NOTICE.txt LICENSE THIRD-PARTY-NOTICES; do
    if [[ -f $documentation/$name || $name == EVALUATION.md || $name == USER-GUIDE.md ]]; then
        install -Dm644 "$documentation/$name" "$build/files/share/doc/$app/$name"
    fi
done

cat > "$build/metadata" <<EOF
[Application]
name=$app_id
runtime=org.freedesktop.Platform/$arch/$runtime_branch
sdk=org.freedesktop.Sdk/$arch/$runtime_branch
EOF

flatpak build-finish --no-inherit-permissions --command="$app" \
    --share=network --share=ipc --socket=wayland --socket=fallback-x11 --device=dri \
    --talk-name=org.freedesktop.secrets "$build"
flatpak build-export --arch="$arch" "$repo" "$build" stable
flatpak build-bundle --arch="$arch" --runtime-repo=https://flathub.org/repo/flathub.flatpakrepo \
    "$repo" "$artifact" "$app_id" stable
ln -T -- "$artifact" "$bundle"
printf 'Created %s\n' "$bundle"
