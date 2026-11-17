#!/bin/sh
# Isolated Xvfb visual review. The caller supplies an already-built executable
# and a new data directory; screenshots contain only this disposable desktop.
set -eu
app=${1:?desktop binary required}
data=${2:?data directory required}
out=${3:?output prefix required}
openbox >"${out}-wm.log" 2>&1 &
wm_pid=$!
XDG_RUNTIME_DIR=/tmp/mqtt-xdg-runtime LIBGL_ALWAYS_SOFTWARE=1 \
VK_ICD_FILENAMES=/tmp/mqtt-no-vulkan-icd.json "$app" --data-dir "$data" >"${out}-app.log" 2>&1 &
app_pid=$!
trap 'kill "$app_pid" "$wm_pid" 2>/dev/null || true' EXIT
sleep 3
xdotool mousemove 1200 74 click 1
sleep 1
xdotool mousemove 280 276 click 1
sleep 1
import -window root "${out}-connection.png"
xdotool mousemove 618 595 click 1
sleep 1
import -window root "${out}-advanced.png"
xdotool mousemove 80 720 click 1
sleep 1
xdotool mousemove 34 74 click 1
sleep 1
import -window root "${out}-settings.png"
xdotool mousemove 20 74 click 1
sleep 1
import -window root "${out}-main.png"
xdotool mousemove 250 176 click 1
sleep 1
import -window root "${out}-value.png"
xdotool key alt+F4
wait "$app_pid"
