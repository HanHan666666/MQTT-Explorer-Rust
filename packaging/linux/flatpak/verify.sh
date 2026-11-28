#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 ]]; then
    echo 'Usage: verify.sh BUNDLE (as root in disposable Docker or on a GitHub-hosted Actions runner)' >&2
    exit 2
fi
if [[ $EUID != 0 || ( ! -f /.dockerenv && ( ${GITHUB_ACTIONS:-} != true || ${RUNNER_ENVIRONMENT:-} != github-hosted ) ) ]]; then
    echo 'Run this verifier as root in disposable Docker or on a GitHub-hosted Actions runner.' >&2
    exit 2
fi

bundle=$(realpath -e -- "$1")
if [[ ! -f $bundle || ! -r $bundle ]]; then
    echo "Expected a readable Flatpak bundle: $bundle" >&2
    exit 2
fi
for tool in dbus-daemon dbus-run-session flatpak runuser timeout useradd userdel xauth Xvfb xvfb-run xwininfo; do
    if ! command -v "$tool" >/dev/null; then
        echo "Missing tool in the verification environment: $tool" >&2
        exit 2
    fi
done

work=$(mktemp -d /tmp/mqtt-flatpak-verify.XXXXXXXX)
account="mqtt-verify-$BASHPID"
home="$work/home"
created_user=false
bus_pid=
cleanup() {
    status=$?
    trap - EXIT
    if [[ -n $bus_pid ]]; then kill "$bus_pid" || status=1; fi
    if [[ $created_user == true ]]; then userdel "$account" || status=1; fi
    rm -rf -- "$work" || status=1
    exit "$status"
}
trap cleanup EXIT

chmod 755 "$work"
useradd --no-create-home --home-dir "$home" --shell /bin/sh "$account"
created_user=true
install -d -o "$account" -m 700 "$home" "$home/runtime"
install -m 644 "$bundle" "$work/input.flatpak"

bus_env=()
if [[ ! -S /run/dbus/system_bus_socket ]]; then
    bus_address="unix:path=$work/system-bus"
    bus_pid=$(dbus-daemon --system --address="$bus_address" --nopidfile --fork --print-pid)
    bus_env=("DBUS_SYSTEM_BUS_ADDRESS=$bus_address")
fi

runuser -u "$account" -- env -u DBUS_SYSTEM_BUS_ADDRESS "${bus_env[@]}" \
    HOME="$home" XDG_CONFIG_HOME="$home/config" XDG_CACHE_HOME="$home/cache" \
    XDG_DATA_HOME="$home/data" XDG_STATE_HOME="$home/state" XDG_RUNTIME_DIR="$home/runtime" \
    FLATPAK_USER_DIR="$home/flatpak" dbus-run-session -- bash -s -- "$work/input.flatpak" <<'SESSION'
set -euo pipefail
app_id=io.github.hanhan666666.MQTTExplorerNext
app_ref="app/$app_id/x86_64/stable"
runtime=org.freedesktop.Platform/x86_64/26.08
timeout -k 5s 60s flatpak --user remote-add flathub https://flathub.org/repo/flathub.flatpakrepo
if ! timeout -k 5s 600s flatpak --user install --noninteractive -y flathub "$runtime"; then
    echo 'Platform install failed; retrying once with downloaded objects.' >&2
    timeout -k 5s 600s flatpak --user install --noninteractive -y flathub "$runtime"
fi
timeout -k 5s 120s flatpak --user install --noninteractive -y --no-deps --bundle "$1"
if [[ $(flatpak --user info --show-runtime "$app_ref") != "$runtime" ]]; then
    echo "The bundle did not install with its expected runtime: $runtime" >&2
    exit 1
fi

smoke_data="$HOME/.var/app/$app_id/data/smoke"
if ! timeout -k 5s 60s xvfb-run -a -s '-screen 0 1280x800x24' bash -s -- "$app_ref" "$smoke_data" <<'DISPLAY_SESSION'
set -euo pipefail
log="$HOME/startup.log"
flatpak run --user --env=LIBGL_ALWAYS_SOFTWARE=1 --env=VK_ICD_FILENAMES=/tmp/nonexistent.json \
    "$1" --smoke-test --data-dir "$2" >"$log" 2>&1 &
desktop=$!
window_seen=false
while kill -0 "$desktop" 2>/dev/null; do
    if [[ $(xwininfo -root -tree) == *'"MQTT Explorer Next":'* ]]; then
        window_seen=true
        break
    fi
    sleep 0.1
done
wait "$desktop"
[[ $window_seen == true ]]
DISPLAY_SESSION
then
    if [[ -f $HOME/startup.log ]]; then cat -- "$HOME/startup.log" >&2; fi
    echo 'The Flatpak did not open and close its main window successfully.' >&2
    exit 1
fi

if [[ ! -s $smoke_data/config.sqlite || ! -s $smoke_data/history.sqlite ]]; then
    echo 'Flatpak did not initialize both isolated startup databases.' >&2
    exit 1
fi
echo 'Verified Flatpak installation, X11 startup and isolated databases.'
SESSION
