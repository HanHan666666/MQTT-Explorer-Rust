#!/usr/bin/env bash
set -euo pipefail

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

if [[ $# -ne 4 ]]; then
    printf 'Usage: bash %s EXECUTABLE VERSION ARCH OUTPUT_DIRECTORY\n' "$0" >&2
    exit 2
fi

version=$2
arch=$3
number='0|[1-9][0-9]*'
identifier="($number|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
semver="^($number)\.($number)\.($number)(-$identifier(\.$identifier)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$"
(export LC_ALL=C; [[ $version =~ $semver ]]) || fail "VERSION must be a SemVer version (for example, 0.1.0): $version"
bundle_version=${version%%[-+]*}

case $arch in
    x64) mach_arch=x86_64 ;;
    arm64) mach_arch=arm64 ;;
    *) fail "ARCH must be x64 or arm64: $arch" ;;
esac

[[ $(uname -s) == Darwin ]] || fail 'Build the DMG on macOS with Xcode Command Line Tools.'
[[ -f $1 && -r $1 ]] || fail "Executable is not a readable file: $1"
case $1 in
    /*) executable=$1 ;;
    *) executable=$PWD/$1 ;;
esac

[[ -d $4 ]] || fail "Output directory must already exist: $4"
case $4 in
    /*) output_dir=$4 ;;
    *) output_dir=$PWD/$4 ;;
esac
image="${output_dir%/}/mqtt-explorer-next-$version-macos-$arch.dmg"
[[ ! -e $image && ! -L $image ]] || fail "Refusing to overwrite $image"

[[ $(file -bL "$executable") == 'Mach-O 64-bit executable '* ]] || fail "Expected a thin Mach-O executable: $executable"
actual_arch=$(lipo -archs "$executable")
[[ $actual_arch == "$mach_arch" ]] || fail "Expected $mach_arch but found $actual_arch: $executable"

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
work=$(mktemp -d "$temp_dir/mqtt-explorer-next-package.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

stage="$work/image"
app="$stage/MQTT Explorer Next.app"
resources="$app/Contents/Resources"
mkdir -p "$app/Contents/MacOS" "$resources"
cp -X "$executable" "$app/Contents/MacOS/mqtt-explorer-next"
chmod 755 "$app/Contents/MacOS/mqtt-explorer-next"
cp -X "$workspace/packaging/EVALUATION.md" "$resources/EVALUATION.md"
cp -X "$workspace/docs/UI.md" "$resources/USER-GUIDE.md"
cp -X "$workspace/LICENSE" "$resources/LICENSE"
if [[ -n $notices ]]; then
    cp -X "$notices" "$resources/THIRD-PARTY-NOTICES"
fi
ln -s /Applications "$stage/Applications"

plist="$app/Contents/Info.plist"
cat > "$plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDisplayName</key>
    <string>MQTT Explorer Next</string>
    <key>CFBundleName</key>
    <string>MQTT Explorer Next</string>
    <key>CFBundleIdentifier</key>
    <string>io.github.hanhan666666.MQTTExplorerNext</string>
    <key>CFBundleExecutable</key>
    <string>mqtt-explorer-next</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$bundle_version</string>
    <key>CFBundleVersion</key>
    <string>$bundle_version</string>
</dict>
</plist>
EOF
plutil -lint "$plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
hdiutil create -srcfolder "$stage" -volname 'MQTT Explorer Next' -fs HFS+ -format UDZO "$image"
