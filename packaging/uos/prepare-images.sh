#!/usr/bin/env bash
set -euo pipefail

out=${1:?Usage: prepare-images.sh NEW_OUTPUT_DIRECTORY}
icon=${UOS_ICON_PNG_BASE64:?Set the approved app icon in the Gitea secret UOS_ICON_PNG_BASE64}
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
screenshots=$here/../../docs/design/images
mkdir -- "$out"
printf '%s' "$icon" | base64 --decode > "$out/icon.png"
dimensions=$(ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height -of csv=p=0 "$out/icon.png")
if [[ ! $dimensions =~ ^png,([1-9][0-9]{1,2}),([1-9][0-9]{1,2})$ ]] ||
    (( BASH_REMATCH[1] != BASH_REMATCH[2] || BASH_REMATCH[1] < 96 || BASH_REMATCH[1] > 512 )); then
    printf 'The approved app icon must be a square PNG from 96 to 512 pixels.\n' >&2
    exit 1
fi

prepare_screenshot() {
    local source=$1 name=$2 background=$3
    ffmpeg -hide_banner -loglevel error -nostdin -i "$screenshots/$source.png" \
        -vf "scale=1200:800:force_original_aspect_ratio=decrease,pad=1200:800:(ow-iw)/2:(oh-ih)/2:color=$background,setsar=1" \
        -frames:v 1 -threads 1 -update 1 "$out/$name.png"
}

prepare_screenshot readme-workspace workspace 0xe8eef2
prepare_screenshot charts-and-json-dark charts 0x222831
prepare_screenshot readme-connection connection 0xe8eef2
