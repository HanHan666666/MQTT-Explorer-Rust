#!/usr/bin/env bash
set -euo pipefail

out=${1:?Usage: prepare-images.sh NEW_OUTPUT_DIRECTORY}
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
screenshots=$here/../../docs/design/images
mkdir -- "$out"
rsvg-convert --width 256 --height 256 --output "$out/icon.png" "$here/icon.svg"

prepare_screenshot() {
    local source=$1 name=$2 background=$3
    ffmpeg -hide_banner -loglevel error -nostdin -i "$screenshots/$source.png" \
        -vf "scale=1200:800:force_original_aspect_ratio=decrease,pad=1200:800:(ow-iw)/2:(oh-ih)/2:color=$background,setsar=1" \
        -frames:v 1 -threads 1 -update 1 "$out/$name.png"
}

prepare_screenshot readme-workspace workspace 0xe8eef2
prepare_screenshot charts-and-json-dark charts 0x222831
prepare_screenshot readme-connection connection 0xe8eef2
