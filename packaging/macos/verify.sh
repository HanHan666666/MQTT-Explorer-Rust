#!/usr/bin/env bash
set -euo pipefail

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

if [[ $# -ne 1 ]]; then
    printf 'Usage: bash %s DMG\n' "$0" >&2
    exit 2
fi

[[ $(uname -s) == Darwin ]] || fail 'Verify the DMG on a matching macOS host.'
[[ -f $1 && -r $1 ]] || fail "DMG is not a readable file: $1"
case $1 in
    /*) image=$1 ;;
    *) image=$PWD/$1 ;;
esac

temp_dir=$(CDPATH= cd -- "${TMPDIR:-/tmp}" && pwd -P)
workspace=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
[[ -f $workspace/LICENSE && -r $workspace/LICENSE && -s $workspace/LICENSE ]] || fail "Expected a readable, nonempty project LICENSE: $workspace/LICENSE"
notices=
if [[ ${THIRD_PARTY_NOTICES+x} ]]; then
    [[ -f $THIRD_PARTY_NOTICES && -r $THIRD_PARTY_NOTICES && -s $THIRD_PARTY_NOTICES ]] || fail "THIRD_PARTY_NOTICES must point to a readable, nonempty regular file: '$THIRD_PARTY_NOTICES'"
    case $THIRD_PARTY_NOTICES in
        /*) notices=$THIRD_PARTY_NOTICES ;;
        *) notices=$PWD/$THIRD_PARTY_NOTICES ;;
    esac
fi
work=$(mktemp -d "$temp_dir/mqtt-explorer-rust-verify.XXXXXXXX")
mountpoint="$work/mount"
attached=false

cleanup() {
    if [[ $attached == true ]] && ! hdiutil detach "$mountpoint"; then
        printf 'Could not detach %s. Temporary files remain in %s.\n' "$mountpoint" "$work" >&2
        return 1
    fi
    if [[ -d $mountpoint ]]; then
        rmdir "$mountpoint" || return 1
    fi
    rm -rf -- "$work"
}

trap 'status=$?; cleanup || status=$?; exit "$status"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

data_dir="$work/data"
mkdir "$mountpoint" "$data_dir"
hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$mountpoint" "$image"
attached=true

app="$mountpoint/MQTT Explorer Rust.app"
plist="$app/Contents/Info.plist"
executable="$app/Contents/MacOS/mqtt-explorer-rust"
resources="$app/Contents/Resources"
[[ -d $app && -x $executable ]] || fail 'The disk image does not contain an executable app bundle.'
[[ -f $resources/EVALUATION.md && -f $resources/USER-GUIDE.md ]] || fail 'The app bundle is missing its documentation.'
[[ -f $resources/LICENSE && ! -L $resources/LICENSE ]] && cmp -s "$workspace/LICENSE" "$resources/LICENSE" || fail 'The app bundle is missing the repository LICENSE or its bytes differ.'
if [[ -n $notices ]]; then
    [[ -f $resources/THIRD-PARTY-NOTICES && ! -L $resources/THIRD-PARTY-NOTICES ]] && cmp -s "$notices" "$resources/THIRD-PARTY-NOTICES" || fail 'The app bundle is missing THIRD-PARTY-NOTICES or its bytes differ from THIRD_PARTY_NOTICES.'
fi
[[ -L $mountpoint/Applications && $(readlink "$mountpoint/Applications") == /Applications ]] || fail 'The disk image is missing its /Applications link.'
plutil -lint "$plist"
[[ $(plutil -extract CFBundleIdentifier raw -o - "$plist") == io.github.hanhan666666.MQTTExplorerRust ]] || fail 'Unexpected app bundle identifier.'
[[ $(plutil -extract CFBundleExecutable raw -o - "$plist") == mqtt-explorer-rust ]] || fail 'Unexpected app bundle executable name.'
[[ $(plutil -extract CFBundlePackageType raw -o - "$plist") == APPL ]] || fail 'The bundle type is not APPL.'
[[ $(plutil -extract CFBundleIconFile raw -o - "$plist") == AppIcon.icns ]] || fail 'The app bundle does not register AppIcon.icns.'
bash "$workspace/packaging/macos/icon.sh" > "$work/expected.icns"
for icon in "$resources/AppIcon.icns" "$mountpoint/.VolumeIcon.icns"; do
    [[ -f $icon && ! -L $icon ]] && cmp -s "$work/expected.icns" "$icon" || fail "Missing or different application icon: $icon"
done
[[ $(xcrun GetFileInfo -ac "$mountpoint") == 1 ]] || fail 'The disk image does not register its custom volume icon.'
dimensions=$(sips -g pixelWidth -g pixelHeight "$resources/AppIcon.icns")
grep -Eq '^[[:space:]]*pixelWidth: 256$' <<< "$dimensions" &&
    grep -Eq '^[[:space:]]*pixelHeight: 256$' <<< "$dimensions" || fail 'macOS did not read a 256 x 256 application icon.'
cmp -s "$workspace/apps/desktop/resources/ICON-NOTICE.txt" "$resources/ICON-NOTICE.txt" || fail 'Missing or different application icon attribution.'
printf '%s\n' 'Verified the original application and volume icons in the mounted disk image.'
[[ $(lipo -archs "$executable") == "$(uname -m)" ]] || fail 'Run the smoke test on a host matching the app architecture.'
codesign --verify --strict "$app"
codesign --verify --strict "$app/Contents/MacOS/mqtt-explorer-cli"
test -s "$app/Contents/Resources/SKILL.md"
version=$(bash "$workspace/packaging/version.sh")
"$app/Contents/MacOS/mqtt-explorer-cli" --version | grep -Fx "mqtt-explorer-cli $version"
"$executable" --smoke-test --data-dir "$data_dir"
[[ -f $data_dir/config.sqlite ]] || fail 'The app did not initialize its isolated smoke data.'
