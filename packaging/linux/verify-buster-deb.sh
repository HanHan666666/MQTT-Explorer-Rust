#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 2 || $# -gt 3 || ! -f $1 || (${3:-} != '' && ${3:-} != --wayland) ]]; then
    echo 'Usage: verify-buster-deb.sh DEB VERSION [--wayland] (inside a disposable Debian 10 container)' >&2
    exit 2
fi
deb=$(realpath -e -- "$1")
version=$2
source /etc/os-release
if [[ $ID != debian || $VERSION_ID != 10 || $(getconf GNU_LIBC_VERSION) != 'glibc 2.28' ]]; then
    echo 'Expected Debian 10 with glibc 2.28.' >&2
    exit 2
fi
package=$(dpkg-deb -f "$deb" Package)
case "$package" in
    mqtt-explorer-rust) bin_dir=/usr/bin ;;
    io.github.hanhan666666.mqttexplorerrust.native) bin_dir=/opt/apps/$package/files/bin ;;
    *) echo "Unexpected package: $package" >&2; exit 2 ;;
esac
[[ $(dpkg-deb -f "$deb" Architecture) == "$(dpkg --print-architecture)" ]]

printf '%s\n' 'deb http://archive.debian.org/debian buster main' \
    'deb http://archive.debian.org/debian-security buster/updates main' > /etc/apt/sources.list
export DEBIAN_FRONTEND=noninteractive
apt-get -o Acquire::Check-Valid-Until=false update -qq
apt-get install -y --no-install-recommends "$deb"
[[ $(getconf GNU_LIBC_VERSION) == 'glibc 2.28' ]]
[[ $(dpkg-query -W -f='${Status}' "$package") == 'install ok installed' ]]
LD_BIND_NOW=1 timeout 15 "$bin_dir/mqtt-explorer-rust" --version | grep -Fx "MQTT Explorer Rust $version"
LD_BIND_NOW=1 timeout 15 "$bin_dir/mqtt-explorer-cli" --version | grep -Fx "mqtt-explorer-cli $version"

if [[ ${3:-} == --wayland ]]; then
    compositor=${WAYLAND_DISPLAY:?Set WAYLAND_DISPLAY to the mounted Wayland socket}
    [[ $compositor == /* && -S $compositor ]]
    printf '%s\n' 'deb http://archive.debian.org/debian buster-backports main' >> /etc/apt/sources.list
    apt-get -o Acquire::Check-Valid-Until=false update -qq
    apt-get install -y --no-install-recommends dbus
    apt-get install -y --no-install-recommends -t buster-backports libegl-mesa0 libgl1-mesa-dri
    [[ $(getconf GNU_LIBC_VERSION) == 'glibc 2.28' ]]
    scratch=$(mktemp -d)
    trap 'rm -rf -- "$scratch"' EXIT
    mkdir -m700 "$scratch/runtime"
    unset DISPLAY
    if ! XDG_RUNTIME_DIR="$scratch/runtime" LIBGL_ALWAYS_SOFTWARE=1 WAYLAND_DEBUG=client \
        timeout 30 dbus-run-session -- "$bin_dir/mqtt-explorer-rust" --smoke-test --data-dir "$scratch/data" \
        > "$scratch/wayland.log" 2>&1; then
        tail -n 80 "$scratch/wayland.log" >&2
        exit 1
    fi
    if ! awk '
        /xdg_wm_base@[0-9]+\.get_xdg_surface\(/ {
            match($0, /xdg_surface@[0-9]+/); role = substr($0, RSTART, RLENGTH)
            match($0, /wl_surface@[0-9]+/); surfaces[role] = substr($0, RSTART, RLENGTH)
        }
        /xdg_surface@[0-9]+\.get_toplevel\(/ {
            match($0, /xdg_surface@[0-9]+/); role = substr($0, RSTART, RLENGTH)
            match($0, /xdg_toplevel@[0-9]+/); toplevels[substr($0, RSTART, RLENGTH)] = surfaces[role]
        }
        /xdg_toplevel@[0-9]+\.set_title\("MQTT Explorer Rust"\)/ {
            match($0, /xdg_toplevel@[0-9]+/); window = toplevels[substr($0, RSTART, RLENGTH)]
            if (window != "") print
        }
        /wl_surface@[0-9]+\.attach\(wl_buffer@/ && window != "" && index($0, window ".attach(") {
            print; rendered = 1; exit
        }
        END { if (!rendered) exit 1 }
    ' "$scratch/wayland.log"; then
        tail -n 80 "$scratch/wayland.log" >&2
        exit 1
    fi
fi
